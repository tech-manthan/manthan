//! Background work of a session: shell commands left running (`bash` with
//! `run_in_background`), background subagents and scheduled prompts. Each is a
//! [`BackgroundTask`]; every change is a `task_updated` event on the session's main thread,
//! `Op::KillTask` stops one, and closing the thread stops them all.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::{
    AgentErrorCode, BackgroundTask, Event, PermissionTarget, TaskId, TaskKind, TaskStatus,
    ThreadId, ToolKind, ToolOutput,
};
use manthan_tools::{Tool, ToolContext, ToolError};
use tokio::io::AsyncReadExt;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::thread::{Inner, Work, error};

/// Bytes of output kept per task (older output is dropped from the front).
const OUTPUT_CAP: usize = 256 * 1024;
/// Longest `monitor` wait.
const MAX_WAIT_SECS: u64 = 300;
/// Most output one `monitor` call returns.
const MONITOR_MAX_CHARS: usize = 30_000;

/// Output of a task: a bounded tail, with a running offset so readers can continue.
#[derive(Default)]
pub(crate) struct Output {
    text: String,
    /// Bytes dropped from the front so far.
    dropped: usize,
}

impl Output {
    pub(crate) fn push(&mut self, more: &str) {
        self.text.push_str(more);
        if self.text.len() > OUTPUT_CAP {
            let mut cut = self.text.len() - OUTPUT_CAP;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
            self.dropped += cut;
        }
    }

    /// Total bytes written so far.
    fn end(&self) -> usize {
        self.dropped + self.text.len()
    }

    /// Text written since `from` (an earlier [`Output::end`]); notes dropped output.
    fn since(&self, from: usize) -> String {
        if from < self.dropped {
            let skipped = self.dropped - from;
            return format!("[{skipped} earlier bytes dropped]\n{}", self.text);
        }
        let mut start = (from - self.dropped).min(self.text.len());
        while !self.text.is_char_boundary(start) {
            start += 1;
        }
        self.text[start..].to_owned()
    }
}

/// One task and what controls it.
struct Entry {
    owner: ThreadId,
    info: BackgroundTask,
    cancel: CancellationToken,
    output: Arc<Mutex<Output>>,
    /// Where the last `monitor` call stopped reading.
    cursor: usize,
    /// Wakes `monitor` waits when output or status changes.
    changed: Arc<Notify>,
    /// The subagent's thread, for `send_message`.
    thread: Option<ThreadId>,
}

#[derive(Default)]
struct Registry {
    /// Every open thread (main threads and subagents).
    threads: HashMap<ThreadId, Weak<Inner>>,
    /// Main thread of each subagent thread.
    owners: HashMap<ThreadId, ThreadId>,
    tasks: HashMap<TaskId, Entry>,
    /// Subagent slots per main thread (`max_parallel`).
    slots: HashMap<ThreadId, Arc<tokio::sync::Semaphore>>,
}

/// Background tasks of every thread of one agent.
#[derive(Default)]
pub(crate) struct Tasks {
    registry: Mutex<Registry>,
}

/// Handle a running task uses to report.
#[derive(Clone)]
pub(crate) struct TaskHandle {
    pub id: TaskId,
    pub cancel: CancellationToken,
    pub output: Arc<Mutex<Output>>,
    changed: Arc<Notify>,
    tasks: Arc<Tasks>,
}

impl TaskHandle {
    /// Appends output.
    pub(crate) fn write(&self, text: &str) {
        self.output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(text);
        self.changed.notify_waiters();
    }

    /// Records the end of the task and tells its main thread with `notice`.
    pub(crate) fn finish(
        &self,
        status: TaskStatus,
        exit_code: Option<i32>,
        notice: Option<String>,
    ) {
        let owner = self.tasks.end(&self.id, status, exit_code);
        self.changed.notify_waiters();
        if let (Some(owner), Some(notice)) = (owner, notice) {
            deliver(&owner, notice, false);
        }
    }
}

impl Tasks {
    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records a newly opened thread; `parent` is set for a subagent's thread.
    pub(crate) fn register(&self, inner: &Arc<Inner>, parent: Option<ThreadId>) {
        let mut reg = self.lock();
        reg.threads.insert(inner.id, Arc::downgrade(inner));
        if let Some(parent) = parent {
            let owner = reg.owners.get(&parent).copied().unwrap_or(parent);
            reg.owners.insert(inner.id, owner);
        } else {
            let permits = usize::try_from(inner.deps().config.subagents.max_parallel.max(1))
                .unwrap_or(usize::MAX)
                .min(tokio::sync::Semaphore::MAX_PERMITS);
            reg.slots
                .insert(inner.id, Arc::new(tokio::sync::Semaphore::new(permits)));
        }
    }

    /// Forgets a subagent's thread.
    pub(crate) fn unregister(&self, id: ThreadId) {
        let mut reg = self.lock();
        reg.threads.remove(&id);
        reg.owners.remove(&id);
    }

    /// An open thread.
    pub(crate) fn thread(&self, id: ThreadId) -> Option<Arc<Inner>> {
        self.lock().threads.get(&id).and_then(Weak::upgrade)
    }

    /// The main thread of `id` (itself for a main thread).
    pub(crate) fn owner_of(&self, id: ThreadId) -> ThreadId {
        self.lock().owners.get(&id).copied().unwrap_or(id)
    }

    /// The open subagent threads under the main thread `owner`.
    pub(crate) fn children_of(&self, owner: ThreadId) -> Vec<Arc<Inner>> {
        let reg = self.lock();
        reg.owners
            .iter()
            .filter(|(_, o)| **o == owner)
            .filter_map(|(id, _)| reg.threads.get(id).and_then(Weak::upgrade))
            .collect()
    }

    /// The subagent slots of `thread`'s session.
    pub(crate) fn slots(&self, thread: ThreadId) -> Option<Arc<tokio::sync::Semaphore>> {
        let reg = self.lock();
        let owner = reg.owners.get(&thread).copied().unwrap_or(thread);
        reg.slots.get(&owner).cloned()
    }

    /// Starts a task for `thread`'s session. Errors when `max_background_tasks` are alive.
    pub(crate) fn start(
        self: &Arc<Self>,
        thread: ThreadId,
        kind: TaskKind,
        title: String,
        parent_cancel: Option<&CancellationToken>,
    ) -> Result<TaskHandle, String> {
        let mut reg = self.lock();
        let owner = reg.owners.get(&thread).copied().unwrap_or(thread);
        let Some(inner) = reg.threads.get(&owner).and_then(Weak::upgrade) else {
            return Err("the session is closed".to_owned());
        };
        let max = inner.deps().config.subagents.max_background_tasks;
        let alive = reg
            .tasks
            .values()
            .filter(|t| t.owner == owner && t.info.status == TaskStatus::Running)
            .count();
        if alive >= usize::try_from(max).unwrap_or(usize::MAX) {
            return Err(format!(
                "{alive} background tasks are already running (the limit is {max}); \
                 wait for one to end or stop one first"
            ));
        }
        let id = TaskId::new_v7();
        let info = BackgroundTask {
            id,
            kind,
            title,
            status: TaskStatus::Running,
            started_at: inner.deps().clock.now(),
            ended_at: None,
            exit_code: None,
        };
        let cancel =
            parent_cancel.map_or_else(CancellationToken::new, CancellationToken::child_token);
        let output = Arc::new(Mutex::new(Output::default()));
        let changed = Arc::new(Notify::new());
        reg.tasks.insert(
            id,
            Entry {
                owner,
                info: info.clone(),
                cancel: cancel.clone(),
                output: Arc::clone(&output),
                cursor: 0,
                changed: Arc::clone(&changed),
                thread: None,
            },
        );
        drop(reg);
        inner.events.emit(Event::TaskUpdated { task: info });
        Ok(TaskHandle {
            id,
            cancel,
            output,
            changed,
            tasks: Arc::clone(self),
        })
    }

    /// Links a background subagent's thread to its task.
    pub(crate) fn set_thread(&self, id: &TaskId, thread: ThreadId) {
        if let Some(entry) = self.lock().tasks.get_mut(id) {
            entry.thread = Some(thread);
        }
    }

    /// Ends a task (first end wins); returns its main thread to notify.
    fn end(&self, id: &TaskId, status: TaskStatus, exit_code: Option<i32>) -> Option<Arc<Inner>> {
        let mut reg = self.lock();
        let entry = reg.tasks.get_mut(id)?;
        if entry.info.status != TaskStatus::Running {
            return None;
        }
        let owner = entry.owner;
        let inner = reg.threads.get(&owner).and_then(Weak::upgrade)?;
        let entry = reg.tasks.get_mut(id)?;
        entry.info.status = status;
        entry.info.exit_code = exit_code;
        entry.info.ended_at = Some(inner.deps().clock.now());
        let info = entry.info.clone();
        drop(reg);
        inner.events.emit(Event::TaskUpdated { task: info });
        Some(inner)
    }

    /// Stops a running task of `owner`'s session.
    pub(crate) fn kill(&self, owner: ThreadId, id: &TaskId) -> Result<(), String> {
        let (cancel, changed) = {
            let reg = self.lock();
            let Some(entry) = reg.tasks.get(id).filter(|t| t.owner == owner) else {
                return Err(format!("no task {id} in this session"));
            };
            if entry.info.status != TaskStatus::Running {
                return Err(format!("task {id} is not running"));
            }
            (entry.cancel.clone(), Arc::clone(&entry.changed))
        };
        cancel.cancel();
        // Recorded now; the task's own end (a later `finish`) changes nothing.
        self.end(id, TaskStatus::Killed, None);
        changed.notify_waiters();
        Ok(())
    }

    /// Stops every task of the main thread `owner` (it is closing).
    pub(crate) fn close(&self, owner: ThreadId) {
        let running: Vec<TaskId> = self
            .lock()
            .tasks
            .values()
            .filter(|t| t.owner == owner && t.info.status == TaskStatus::Running)
            .map(|t| t.info.id)
            .collect();
        for id in running {
            let _ = self.kill(owner, &id);
        }
        let mut reg = self.lock();
        reg.tasks.retain(|_, t| t.owner != owner);
        reg.threads.remove(&owner);
        reg.slots.remove(&owner);
    }

    /// The tasks of `owner`'s session, oldest first.
    fn list(&self, owner: ThreadId) -> Vec<BackgroundTask> {
        let mut list: Vec<BackgroundTask> = self
            .lock()
            .tasks
            .values()
            .filter(|t| t.owner == owner)
            .map(|t| t.info.clone())
            .collect();
        list.sort_by_key(|t| (t.started_at, t.id.to_string()));
        list
    }

    /// The running subagent thread of a task, for `send_message`.
    pub(crate) fn subagent_thread(
        &self,
        owner: ThreadId,
        id: &TaskId,
    ) -> Result<Arc<Inner>, String> {
        let reg = self.lock();
        let Some(entry) = reg.tasks.get(id).filter(|t| t.owner == owner) else {
            return Err(format!("no task {id} in this session"));
        };
        if entry.info.kind != TaskKind::Subagent {
            return Err(format!("task {id} is not a subagent"));
        }
        if entry.info.status != TaskStatus::Running {
            return Err(format!(
                "task {id} has ended; its result was sent to you already"
            ));
        }
        entry
            .thread
            .and_then(|t| reg.threads.get(&t).and_then(Weak::upgrade))
            .ok_or_else(|| format!("task {id} has not started its thread yet"))
    }
}

/// Hands `text` to a main thread: with the next model call of a running turn, else with the
/// next turn, or (`start`) as a new turn right away.
pub(crate) fn deliver(inner: &Arc<Inner>, text: String, start: bool) {
    let input = manthan_agent_protocol::UserInput {
        content: vec![manthan_agent_protocol::UserContent::Text { text }],
    };
    let mut control = inner.control();
    if control.closed {
        return;
    }
    if control.running.is_none() && start {
        inner.start(&mut control, Work::Turn(input));
    } else {
        control.steers.push_back(input);
    }
}

/// `Op::KillTask` on `inner`.
pub(crate) fn kill(inner: &Inner, id: &TaskId) -> Result<(), manthan_agent_protocol::AgentError> {
    let tasks = &inner.shared.tasks;
    tasks
        .kill(tasks.owner_of(inner.id), id)
        .map_err(|m| error(AgentErrorCode::Internal, m))
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::InvalidInput(message.into())
}

fn owner_inner(tasks: &Tasks, thread: ThreadId) -> Result<Arc<Inner>, ToolError> {
    tasks
        .thread(tasks.owner_of(thread))
        .ok_or_else(|| ToolError::Internal("the session is closed".to_owned()))
}

/// `bash` with a `run_in_background` switch: in the background the command runs as a task
/// and the call returns at once; otherwise the wrapped tool runs it.
pub(crate) struct BackgroundBash {
    pub inner: Arc<dyn Tool>,
    pub tasks: Arc<Tasks>,
    description: String,
}

impl BackgroundBash {
    pub(crate) fn new(inner: Arc<dyn Tool>, tasks: Arc<Tasks>) -> Self {
        let description = format!(
            "{}\n\nSet `run_in_background: true` for commands that keep running (servers, \
             watchers, long builds): the call returns a task id at once, you are told when the \
             command ends, and the `monitor` tool reads its output.",
            inner.description()
        );
        Self {
            inner,
            tasks,
            description,
        }
    }
}

/// Splits `run_in_background` off a `bash` input.
fn split_background(input: &serde_json::Value) -> Result<(serde_json::Value, bool), ToolError> {
    let mut rest = input.clone();
    let background = match rest
        .as_object_mut()
        .and_then(|o| o.remove("run_in_background"))
    {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => b,
        Some(_) => return Err(invalid("`run_in_background` must be true or false")),
    };
    Ok((rest, background))
}

#[async_trait]
impl Tool for BackgroundBash {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> serde_json::Value {
        let mut schema = self.inner.input_schema();
        if let Some(props) = schema
            .get_mut("properties")
            .and_then(serde_json::Value::as_object_mut)
        {
            props.insert(
                "run_in_background".to_owned(),
                serde_json::json!({
                    "type": "boolean",
                    "description": "Run as a background task and return at once."
                }),
            );
        }
        schema
    }

    fn kind(&self) -> ToolKind {
        self.inner.kind()
    }

    fn is_read_only(&self) -> bool {
        self.inner.is_read_only()
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let (rest, _) = split_background(input)?;
        self.inner.permission_target(&rest, ctx)
    }

    async fn preview(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<Option<manthan_agent_protocol::ApprovalDetail>, ToolError> {
        let (rest, _) = split_background(input)?;
        self.inner.preview(&rest, ctx).await
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let (rest, background) = split_background(&input)?;
        if !background {
            return self.inner.run(rest, ctx).await;
        }
        // The wrapped tool parses and checks the input; its target gives the command and
        // the folder it runs in.
        let PermissionTarget::Command { command, cwd } =
            self.inner.permission_target(&rest, &ctx)?
        else {
            return Err(ToolError::Internal("bash gave no command".to_owned()));
        };
        let title = command
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(80)
            .collect();
        let task = self
            .tasks
            .start(ctx.thread_id, TaskKind::Shell, title, None)
            .map_err(ToolError::Internal)?;
        let spec = shell_spec(&command, &cwd, &ctx);
        let spec = match &ctx.sandbox {
            Some(sandbox) => match sandbox.wrap(spec) {
                Ok(spec) => spec,
                Err(e) => {
                    task.finish(TaskStatus::Failed, None, None);
                    return Err(ToolError::Internal(format!(
                        "the sandbox refused the command: {e}"
                    )));
                }
            },
            None => spec,
        };
        let id = task.id;
        match spawn_shell(&spec) {
            Ok(child) => {
                tokio::spawn(watch_shell(child, task, command.clone()));
            }
            Err(e) => {
                task.finish(TaskStatus::Failed, None, None);
                return Err(ToolError::Internal(format!(
                    "could not start the command: {e}"
                )));
            }
        }
        Ok(ToolOutput {
            content: format!(
                "Started in the background as task {id}. You will be told when it ends; \
                 call `monitor` with this task id to read its output."
            ),
            is_error: false,
            truncation: None,
            images: Vec::new(),
        })
    }
}

fn shell_spec(
    command: &str,
    cwd: &std::path::Path,
    ctx: &ToolContext,
) -> manthan_sandbox::CommandSpec {
    let program = ctx.config.shell.clone().unwrap_or_else(|| {
        if cfg!(windows) {
            "cmd".to_owned()
        } else {
            "sh".to_owned()
        }
    });
    let flag = if cfg!(windows) && program.eq_ignore_ascii_case("cmd") {
        "/C"
    } else {
        "-c"
    };
    let mut env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    for name in &ctx.config.bash_env_remove {
        env.remove(name);
    }
    manthan_sandbox::CommandSpec {
        program,
        args: vec![flag.to_owned(), command.to_owned()],
        cwd: cwd.to_path_buf(),
        env,
        clear_env: true,
    }
}

fn spawn_shell(spec: &manthan_sandbox::CommandSpec) -> std::io::Result<tokio::process::Child> {
    let mut cmd = tokio::process::Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if spec.clear_env {
        cmd.env_clear();
    }
    cmd.envs(&spec.env);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd.spawn()
}

/// Kills a process group (its whole tree, unless something left the group).
fn kill_tree(pid: Option<u32>) {
    let Some(pid) = pid else {
        return;
    };
    #[cfg(unix)]
    let _ = std::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    #[cfg(windows)]
    let _ = std::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
}

async fn pump(mut from: impl tokio::io::AsyncRead + Unpin, task: TaskHandle) {
    let mut buf = vec![0_u8; 8192];
    let mut carry = Vec::new();
    loop {
        match from.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                carry.extend_from_slice(&buf[..n]);
                // Keeps a cut multi-byte character for the next read.
                let valid = match std::str::from_utf8(&carry) {
                    Err(e) if e.error_len().is_none() => e.valid_up_to(),
                    Ok(_) | Err(_) => carry.len(),
                };
                let text = String::from_utf8_lossy(&carry[..valid]).into_owned();
                carry.drain(..valid);
                task.write(&text);
            }
        }
    }
    if !carry.is_empty() {
        task.write(&String::from_utf8_lossy(&carry));
    }
}

async fn watch_shell(mut child: tokio::process::Child, task: TaskHandle, command: String) {
    let pid = child.id();
    let out = child
        .stdout
        .take()
        .map(|o| tokio::spawn(pump(o, task.clone())));
    let err = child
        .stderr
        .take()
        .map(|e| tokio::spawn(pump(e, task.clone())));
    let short: String = command.chars().take(80).collect();
    let status = tokio::select! {
        s = child.wait() => Some(s),
        () = task.cancel.cancelled() => None,
    };
    let Some(status) = status else {
        kill_tree(pid);
        let _ = child.kill().await;
        task.finish(TaskStatus::Killed, None, None);
        return;
    };
    // Output still in the pipes; a grandchild holding them open does not keep this waiting.
    for pumped in [out, err].into_iter().flatten() {
        let _ = tokio::time::timeout(Duration::from_secs(2), pumped).await;
    }
    kill_tree(pid);
    let id = task.id;
    match status {
        Ok(s) if s.success() => task.finish(
            TaskStatus::Completed,
            s.code(),
            Some(format!(
                "Background task {id} (`{short}`) finished with exit code 0. Call `monitor` with \
                 its id to read the output."
            )),
        ),
        Ok(s) => {
            let code = s.code();
            let shown = code.map_or_else(|| "a signal".to_owned(), |c| format!("exit code {c}"));
            task.finish(
                TaskStatus::Failed,
                code,
                Some(format!(
                    "Background task {id} (`{short}`) failed with {shown}. Call `monitor` with \
                     its id to read the output."
                )),
            );
        }
        Err(e) => task.finish(
            TaskStatus::Failed,
            None,
            Some(format!(
                "Background task {id} (`{short}`) could not be waited for: {e}"
            )),
        ),
    }
}

/// `monitor`: lists the session's background tasks, or reads one task's new output,
/// optionally waiting for text to appear or for the task to end.
pub(crate) struct MonitorTool {
    pub tasks: Arc<Tasks>,
}

fn status_word(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Running => "running",
        TaskStatus::Completed => "completed",
        TaskStatus::Failed => "failed",
        TaskStatus::Killed => "killed",
    }
}

fn kind_word(k: TaskKind) -> &'static str {
    match k {
        TaskKind::Shell => "shell",
        TaskKind::Subagent => "subagent",
        TaskKind::Scheduled => "scheduled",
        _ => "task",
    }
}

#[async_trait]
impl Tool for MonitorTool {
    fn name(&self) -> &'static str {
        "monitor"
    }

    fn description(&self) -> &'static str {
        "Watch background tasks. Without `task_id`, lists this session's tasks and their state. \
         With `task_id`, returns the task's output written since the last call and its state; \
         `wait_seconds` waits up to that long for the task to end or for `until` (plain text) \
         to appear in new output."
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "task_id": {"type": "string", "description": "The task (from bash or task)."},
                "wait_seconds": {"type": "integer", "minimum": 0, "maximum": MAX_WAIT_SECS},
                "until": {"type": "string", "description": "Stop waiting when this text appears."}
            },
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn permission_target(
        &self,
        _input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::None)
    }

    #[allow(clippy::too_many_lines)] // list, wait, then read
    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let obj = input
            .as_object()
            .ok_or_else(|| invalid("the input must be an object"))?;
        if let Some(k) = obj
            .keys()
            .find(|k| !matches!(k.as_str(), "task_id" | "wait_seconds" | "until"))
        {
            return Err(invalid(format!("unknown field `{k}`")));
        }
        let owner = self.tasks.owner_of(ctx.thread_id);
        let Some(task_id) = obj.get("task_id") else {
            let list = self.tasks.list(owner);
            if list.is_empty() {
                return Ok(text_output("No background tasks in this session."));
            }
            let lines: Vec<String> = list
                .iter()
                .map(|t| {
                    format!(
                        "{}  {}  {}  {}",
                        t.id,
                        kind_word(t.kind),
                        status_word(t.status),
                        t.title
                    )
                })
                .collect();
            return Ok(text_output(&lines.join("\n")));
        };
        let task_id: TaskId = task_id
            .as_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| invalid("`task_id` must be a task id such as task_…"))?;
        let wait = match obj.get("wait_seconds") {
            None | Some(serde_json::Value::Null) => 0,
            Some(v) => v
                .as_u64()
                .filter(|s| *s <= MAX_WAIT_SECS)
                .ok_or_else(|| invalid(format!("`wait_seconds` must be 0 to {MAX_WAIT_SECS}")))?,
        };
        let until = match obj.get("until") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(_) => return Err(invalid("`until` must be non-empty text")),
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
        loop {
            let (changed, done, seen) = {
                let reg = self.tasks.lock();
                let Some(entry) = reg.tasks.get(&task_id).filter(|t| t.owner == owner) else {
                    return Err(invalid(format!("no task {task_id} in this session")));
                };
                let out = entry.output.lock().unwrap_or_else(PoisonError::into_inner);
                let fresh = out.since(entry.cursor);
                let seen = until.as_ref().is_some_and(|u| fresh.contains(u.as_str()));
                (
                    Arc::clone(&entry.changed),
                    entry.info.status != TaskStatus::Running,
                    seen,
                )
            };
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if done || seen || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::select! {
                () = notified => {}
                () = tokio::time::sleep_until(deadline) => {}
                () = ctx.cancel.cancelled() => return Err(ToolError::Cancelled),
            }
        }
        let mut reg = self.tasks.lock();
        let Some(entry) = reg.tasks.get_mut(&task_id) else {
            return Err(invalid(format!("no task {task_id} in this session")));
        };
        let (mut fresh, end) = {
            let out = entry.output.lock().unwrap_or_else(PoisonError::into_inner);
            (out.since(entry.cursor), out.end())
        };
        entry.cursor = end;
        if fresh.len() > MONITOR_MAX_CHARS {
            let mut cut = fresh.len() - MONITOR_MAX_CHARS;
            while !fresh.is_char_boundary(cut) {
                cut += 1;
            }
            fresh = format!("[{cut} bytes skipped]\n{}", &fresh[cut..]);
        }
        let info = &entry.info;
        let code = info
            .exit_code
            .map(|c| format!(", exit code {c}"))
            .unwrap_or_default();
        let head = format!(
            "Task {} ({}) is {}{code}.",
            info.id,
            kind_word(info.kind),
            status_word(info.status)
        );
        let body = if fresh.is_empty() {
            "No new output.".to_owned()
        } else {
            fresh
        };
        Ok(text_output(&format!("{head}\n{body}")))
    }
}

fn text_output(text: &str) -> ToolOutput {
    ToolOutput {
        content: text.to_owned(),
        is_error: false,
        truncation: None,
        images: Vec::new(),
    }
}

/// `schedule`: a prompt sent to this session later, once or repeatedly, while it is open.
pub(crate) struct ScheduleTool {
    pub tasks: Arc<Tasks>,
}

/// Shortest delay or interval.
const MIN_SCHEDULE_SECS: u64 = 1;
/// Longest delay or interval (a day).
const MAX_SCHEDULE_SECS: u64 = 86_400;

fn seconds(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<u64>, ToolError> {
    match obj.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|s| (MIN_SCHEDULE_SECS..=MAX_SCHEDULE_SECS).contains(s))
            .map(Some)
            .ok_or_else(|| {
                invalid(format!(
                    "`{key}` must be {MIN_SCHEDULE_SECS} to {MAX_SCHEDULE_SECS} seconds"
                ))
            }),
    }
}

#[async_trait]
impl Tool for ScheduleTool {
    fn name(&self) -> &'static str {
        "schedule"
    }

    fn description(&self) -> &'static str {
        "Send a prompt to this session later, while it stays open: once after `after_seconds`, \
         or every `every_seconds` (at most `times` runs). Each run starts a turn with the \
         prompt, or joins the running turn. Returns a task id; the user can stop it with /tasks."
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "prompt": {"type": "string"},
                "after_seconds": {"type": "integer", "minimum": MIN_SCHEDULE_SECS, "maximum": MAX_SCHEDULE_SECS},
                "every_seconds": {"type": "integer", "minimum": MIN_SCHEDULE_SECS, "maximum": MAX_SCHEDULE_SECS},
                "times": {"type": "integer", "minimum": 1}
            },
            "required": ["prompt"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Internal
    }

    fn permission_target(
        &self,
        _input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::None)
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let obj = input
            .as_object()
            .ok_or_else(|| invalid("the input must be an object"))?;
        if let Some(k) = obj.keys().find(|k| {
            !matches!(
                k.as_str(),
                "prompt" | "after_seconds" | "every_seconds" | "times"
            )
        }) {
            return Err(invalid(format!("unknown field `{k}`")));
        }
        let prompt = obj
            .get("prompt")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| invalid("`prompt` (non-empty text) is required"))?
            .to_owned();
        let after = seconds(obj, "after_seconds")?;
        let every = seconds(obj, "every_seconds")?;
        let times = match obj.get("times") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .filter(|t| *t >= 1)
                    .ok_or_else(|| invalid("`times` must be 1 or more"))?,
            ),
        };
        if after.is_none() && every.is_none() {
            return Err(invalid("give `after_seconds`, `every_seconds` or both"));
        }
        let runs = if every.is_some() { times } else { Some(1) };
        let first = after.or(every).unwrap_or(MIN_SCHEDULE_SECS);
        let title = match every {
            Some(e) => format!(
                "every {e} s: {}",
                prompt.chars().take(60).collect::<String>()
            ),
            None => format!(
                "in {first} s: {}",
                prompt.chars().take(60).collect::<String>()
            ),
        };
        let task = self
            .tasks
            .start(ctx.thread_id, TaskKind::Scheduled, title, None)
            .map_err(ToolError::Internal)?;
        let owner = owner_inner(&self.tasks, ctx.thread_id)?;
        let id = task.id;
        tokio::spawn(run_schedule(
            Arc::downgrade(&owner),
            task,
            prompt,
            first,
            every,
            runs,
        ));
        let when = match (every, runs) {
            (Some(e), Some(n)) => format!("every {e} s, {n} times, first in {first} s"),
            (Some(e), None) => format!("every {e} s until stopped, first in {first} s"),
            (None, _) => format!("once, in {first} s"),
        };
        Ok(text_output(&format!("Scheduled as task {id}: {when}.")))
    }
}

async fn run_schedule(
    owner: Weak<Inner>,
    task: TaskHandle,
    prompt: String,
    first: u64,
    every: Option<u64>,
    runs: Option<u64>,
) {
    let mut wait = first;
    let mut done = 0_u64;
    loop {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(wait)) => {}
            () = task.cancel.cancelled() => {
                task.finish(TaskStatus::Killed, None, None);
                return;
            }
        }
        let Some(inner) = owner.upgrade() else {
            task.finish(TaskStatus::Killed, None, None);
            return;
        };
        done += 1;
        task.write(&format!("run {done}\n"));
        deliver(&inner, prompt.clone(), true);
        drop(inner);
        if runs.is_some_and(|n| done >= n) {
            task.finish(TaskStatus::Completed, None, None);
            return;
        }
        let Some(e) = every else {
            task.finish(TaskStatus::Completed, None, None);
            return;
        };
        wait = e;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_keeps_a_bounded_tail_and_offsets() {
        let mut out = Output::default();
        out.push("hello ");
        let mark = out.end();
        out.push("world");
        assert_eq!(out.since(mark), "world");
        assert_eq!(out.since(0), "hello world");
        out.push(&"x".repeat(OUTPUT_CAP));
        assert!(out.text.len() <= OUTPUT_CAP);
        assert!(out.since(0).starts_with("[11 earlier bytes dropped]"));
        assert_eq!(out.since(out.end()), "");
    }

    #[test]
    fn output_cuts_on_character_boundaries() {
        let mut out = Output::default();
        out.push(&"é".repeat(OUTPUT_CAP));
        assert!(out.text.len() <= OUTPUT_CAP);
        assert!(out.text.chars().all(|c| c == 'é'));
        // A cursor in the middle of a character moves to the next one.
        let text = out.since(out.dropped + 1);
        assert!(text.chars().all(|c| c == 'é'));
    }

    #[test]
    fn run_in_background_is_split_off() {
        let (rest, bg) =
            split_background(&serde_json::json!({"command": "ls", "run_in_background": true}))
                .unwrap();
        assert!(bg);
        assert_eq!(rest, serde_json::json!({"command": "ls"}));
        let (_, bg) = split_background(&serde_json::json!({"command": "ls"})).unwrap();
        assert!(!bg);
        assert!(split_background(&serde_json::json!({"run_in_background": "yes"})).is_err());
    }
}
