//! `bash`: commands in a persistent shell (one per thread) inside a PTY (`portable-pty`).
//!
//! The shell starts without rc files (`bash --noprofile --norc`, `zsh -f`, plain `sh`) and
//! inherits the agent's environment minus `tools.bash_env_remove` (its own settings and API
//! keys), with pagers and colours turned off. Each command is
//! written to a script file and sourced, so `cd`, `export` and functions persist between
//! calls, multi-line commands and heredocs work, and stdin is `/dev/null` (a command that
//! waits for input fails instead of hanging). Output is framed by markers that `printf`
//! builds, so the echo of the typed line never matches them.
//!
//! Needs a POSIX shell. On Windows set `tools.shell` to one (Git Bash, MSYS2 or WSL `bash.exe`);
//! `cmd.exe` and PowerShell are refused with a message saying so.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::{ApprovalDetail, ThreadId};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use schemars::JsonSchema;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::time::Instant;

use manthan_sandbox::{CommandSandbox, CommandSpec, SandboxError, blocked};

use crate::output::{create_private_dir, finish, model_error, open_new_private};
use crate::{PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input, paths};

const DESCRIPTION: &str = "Run a shell command in a persistent shell: the working directory, \
exported variables and functions carry over to the next call. Output (stdout and stderr \
together, colours removed) is returned with the exit code. Commands get no input (stdin is \
empty), so use non-interactive flags (`-y`, `--no-pager`). Long-running commands are stopped at \
`timeout_secs` and the shell restarts. Prefer the read, grep, glob and edit tools over cat, grep, \
find and sed.";

/// Bytes kept in memory per command; beyond it the middle of the output is dropped.
const MAX_CAPTURE_BYTES: usize = 16 * 1024 * 1024;
/// How long a new shell may take to become ready.
const START_TIMEOUT: Duration = Duration::from_secs(15);

/// Input of `bash`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BashInput {
    /// The command line (may span several lines).
    pub command: String,
    /// Stop the command after this many seconds (default and maximum from config).
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

/// One shell process in a PTY.
struct Shell {
    writer: Box<dyn std::io::Write + Send>,
    /// `None` only while dropping.
    child: Option<Box<dyn Child + Send + Sync>>,
    /// `None` only while dropping.
    master: Option<Box<dyn MasterPty + Send>>,
    rx: mpsc::UnboundedReceiver<Vec<u8>>,
    /// Bytes read after the last complete command.
    pending: Vec<u8>,
    script_dir: PathBuf,
    /// The sandbox it was started in (`None`: unconfined).
    sandbox: Option<Arc<CommandSandbox>>,
}

/// Why a shell did not start.
enum StartError {
    /// The environment failed.
    Tool(ToolError),
    /// The sandbox could not confine it (unavailable here, or the policy cannot be applied).
    Sandbox(SandboxError),
}

impl From<ToolError> for StartError {
    fn from(e: ToolError) -> Self {
        Self::Tool(e)
    }
}

/// Whether a shell started under `have` may run a command that asks for `want`.
fn same_sandbox(have: Option<&Arc<CommandSandbox>>, want: Option<&Arc<CommandSandbox>>) -> bool {
    match (have, want) {
        (None, None) => true,
        (Some(a), Some(b)) => a.same_confinement(b),
        _ => false,
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // Killing waits for the processes to exit, so it runs on its own thread, never on the
        // async runtime.
        let child = self.child.take();
        let master = self.master.take();
        let _ = std::thread::Builder::new()
            .name("manthan-bash-kill".to_owned())
            .spawn(move || kill_tree(child, master));
    }
}

/// Process ids whose controlling terminal is `tty` (`ps -t`; macOS `pkill -t` does not
/// match PTYs).
#[cfg(unix)]
fn processes_on_tty(tty: &str) -> Vec<String> {
    std::process::Command::new("ps")
        .args(["-o", "pid=", "-t", tty])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .filter(|p| p.chars().all(|c| c.is_ascii_digit()))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Kills every process of a shell's session, then reaps the shell.
///
/// On Unix every process started from the shell (pipelines, background jobs, commands that
/// ignore `SIGHUP`) has the PTY as its controlling terminal, so killing what `ps -t <tty>` lists reaches
/// the whole tree; only a process that left the session (`setsid`, daemons) escapes. The PTY
/// stays open until the kill is done, so its name cannot be reused by another program first.
fn kill_tree(
    child: Option<Box<dyn Child + Send + Sync>>,
    master: Option<Box<dyn MasterPty + Send>>,
) {
    #[cfg(unix)]
    if let Some(tty) = master.as_ref().and_then(|m| m.tty_name()) {
        let tty = tty.to_string_lossy();
        let tty = tty.strip_prefix("/dev/").unwrap_or(&tty).to_owned();
        // A few rounds, in case a process forked while the first round ran.
        for _ in 0..3 {
            let pids = processes_on_tty(&tty);
            if pids.is_empty() {
                break;
            }
            let _ = std::process::Command::new("kill")
                .arg("-KILL")
                .args(&pids)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    if let Some(mut child) = child {
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill();
        }
        // Reap it, so no zombie is left.
        let _ = child.wait();
    }
    drop(master);
}

/// A unique marker id.
fn nonce() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{:x}{:x}{n:x}", std::process::id(), t & 0xffff_ffff_ffff)
}

/// Single-quotes `s` for a POSIX shell.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The shell program to run, or a message for the model when none is usable.
pub fn shell_program(configured: Option<&str>) -> Result<String, String> {
    let program = match configured.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_owned(),
        None => match std::env::var("SHELL").ok().filter(|s| !s.trim().is_empty()) {
            Some(s) => s,
            None if cfg!(windows) => {
                return Err(
                    "bash needs a POSIX shell, and none is configured on Windows. Set \
                            tools.shell to bash.exe (Git Bash, MSYS2 or WSL) in config.toml."
                        .to_owned(),
                );
            }
            None => "/bin/sh".to_owned(),
        },
    };
    let name = shell_name(&program);
    if matches!(
        name.as_str(),
        "cmd" | "powershell" | "pwsh" | "fish" | "nu" | "elvish"
    ) {
        return Err(format!(
            "The configured shell {program} is not a POSIX shell, which bash needs. Set \
             tools.shell to bash, zsh or sh."
        ));
    }
    Ok(program)
}

/// Lower-case file stem of a shell path (`/bin/zsh` → `zsh`, `bash.exe` → `bash`).
fn shell_name(program: &str) -> String {
    Path::new(program)
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Parts of a shell running in a PTY: writer, child, master, output receiver.
type PtyParts = (
    Box<dyn std::io::Write + Send>,
    Box<dyn Child + Send + Sync>,
    Box<dyn MasterPty + Send>,
    mpsc::UnboundedReceiver<Vec<u8>>,
);

/// The shell's command: `program` with its no-rc flags, in `cwd`, with pagers and colours off.
fn shell_command(program: &str, cwd: &Path) -> CommandSpec {
    let args: Vec<String> = match shell_name(program).as_str() {
        "bash" => vec!["--noprofile".to_owned(), "--norc".to_owned()],
        "zsh" => vec!["-f".to_owned()],
        _ => Vec::new(),
    };
    let env = [
        ("TERM", "dumb"),
        ("NO_COLOR", "1"),
        ("PAGER", "cat"),
        ("GIT_PAGER", "cat"),
        ("MANPAGER", "cat"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("PS1", ""),
        ("PS2", ""),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    CommandSpec {
        program: program.to_owned(),
        args,
        cwd: cwd.to_path_buf(),
        env,
        clear_env: false,
    }
}

/// Opens a PTY, starts `command` inside it and a thread that forwards its output.
async fn spawn_pty(command: CommandSpec, env_remove: &[String]) -> Result<PtyParts, ToolError> {
    let program_owned = command.program.clone();
    let removed = env_removal(env_remove)?;
    tokio::task::spawn_blocking(move || {
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows: 50,
                cols: 200,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| ToolError::Internal(format!("cannot open a PTY: {e:#}")))?;
        let mut cmd = CommandBuilder::new(&program_owned);
        cmd.args(&command.args);
        cmd.cwd(&command.cwd);
        if command.clear_env {
            cmd.env_clear();
        }
        for (name, _) in std::env::vars_os() {
            if removed.is_match(&name) {
                cmd.env_remove(&name);
            }
        }
        for (k, v) in &command.env {
            cmd.env(k, v);
        }
        let child = pair.slave.spawn_command(cmd).map_err(|e| {
            ToolError::Internal(format!("cannot start the shell {program_owned}: {e:#}"))
        })?;
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| ToolError::Internal(format!("cannot read the PTY: {e:#}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| ToolError::Internal(format!("cannot write the PTY: {e:#}")))?;
        let (tx, rx) = mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("manthan-bash-pty".to_owned())
            .spawn(move || {
                let mut buf = vec![0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|e| ToolError::Internal(format!("cannot start the PTY reader: {e}")))?;
        Ok::<_, ToolError>((writer, child, pair.master, rx))
    })
    .await
    .map_err(|e| ToolError::Internal(format!("shell start failed: {e}")))?
}

/// Matcher for the names in `tools.bash_env_remove`.
fn env_removal(patterns: &[String]) -> Result<globset::GlobSet, ToolError> {
    let mut set = globset::GlobSetBuilder::new();
    for pattern in patterns {
        let glob = globset::Glob::new(pattern).map_err(|e| {
            ToolError::Internal(format!(
                "tools.bash_env_remove: invalid pattern {pattern:?}: {e}"
            ))
        })?;
        set.add(glob);
    }
    set.build()
        .map_err(|e| ToolError::Internal(format!("tools.bash_env_remove: {e}")))
}

impl Shell {
    /// Starts `program` in `cwd` and waits until it is ready.
    async fn start(
        program: &str,
        cwd: &Path,
        script_dir: PathBuf,
        env_remove: &[String],
        sandbox: Option<&Arc<CommandSandbox>>,
    ) -> Result<Self, StartError> {
        create_private_dir(&script_dir)
            .map_err(|e| ToolError::Internal(format!("cannot create the bash script dir: {e}")))?;
        let mut command = shell_command(program, cwd);
        if let Some(sb) = sandbox {
            command = sb.wrap(command).map_err(StartError::Sandbox)?;
        }
        let (writer, child, master, rx) = spawn_pty(command, env_remove).await?;

        let mut shell = Self {
            writer,
            child: Some(child),
            master: Some(master),
            rx,
            pending: Vec::new(),
            script_dir,
            sandbox: sandbox.cloned(),
        };
        let id = nonce();
        // Only builtins this shell has: a failing special builtin may abort the whole line.
        let specific = match shell_name(program).as_str() {
            "bash" => " set +o emacs +o vi;",
            "zsh" => " PROMPT=''; RPROMPT=''; unsetopt PROMPT_SP PROMPT_CR ZLE;",
            _ => "",
        };
        // `set +m`: no job control. The shell is interactive (its stdin is a terminal), so it
        // would put every command in its own process group, and under load bash then races
        // the child over `setpgid` and prints "child setpgid ... Operation not permitted"
        // into the command's output. Commands get no terminal input anyway, and the kill on
        // timeout finds processes by terminal, not by process group.
        let init = format!(
            " stty -echo 2>/dev/null; set +m 2>/dev/null; PS1=''; PS2='';{specific} \
             printf '__MANTHAN_%s_READY__\\n' {id}\n"
        );
        shell.send(&init).map_err(StartError::Tool)?;
        let marker = format!("__MANTHAN_{id}_READY__");
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            if let Some(pos) = find(&shell.pending, marker.as_bytes()) {
                let after = pos + marker.len();
                if let Some(nl) = shell.pending[after..].iter().position(|&b| b == b'\n') {
                    shell.pending.drain(..=after + nl);
                    return Ok(shell);
                }
            }
            match tokio::time::timeout_at(deadline, shell.rx.recv()).await {
                Ok(Some(chunk)) => shell.pending.extend_from_slice(&chunk),
                Ok(None) => {
                    return Err(ToolError::Internal(format!(
                        "the shell {program} exited at start: {}",
                        clean(&shell.pending).trim()
                    ))
                    .into());
                }
                Err(_) => {
                    return Err(ToolError::Internal(format!(
                        "the shell {program} did not start within {START_TIMEOUT:?}"
                    ))
                    .into());
                }
            }
        }
    }

    fn send(&mut self, text: &str) -> Result<(), ToolError> {
        self.writer
            .write_all(text.as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| ToolError::Internal(format!("cannot write to the shell: {e}")))
    }
}

/// Position of `needle` in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// PTY bytes to text for the model: CRLF to LF, carriage-return overwrites applied (progress
/// bars keep their last state), ANSI escapes removed, tabs kept.
pub fn clean(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for (i, line) in bytes.split(|&b| b == b'\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let line = match line.iter().rposition(|&b| b == b'\r') {
            Some(cr) => &line[cr + 1..],
            None => line,
        };
        // `strip_ansi_escapes` drops tabs: strip each tab-separated piece.
        for (j, piece) in line.split(|&b| b == b'\t').enumerate() {
            if j > 0 {
                out.push('\t');
            }
            out.push_str(&String::from_utf8_lossy(&strip_ansi_escapes::strip(piece)));
        }
    }
    out
}

/// How a command ended.
enum End {
    /// Finished with this exit code; the shell is now in this directory.
    Done { code: i32, cwd: Option<PathBuf> },
    /// The shell exited (the command ran `exit`, or the shell died).
    ShellExited,
    /// Ran past its timeout.
    TimedOut(Duration),
}

/// Captured output with a memory cap: the middle is dropped beyond [`MAX_CAPTURE_BYTES`].
#[derive(Default)]
struct Capture {
    bytes: Vec<u8>,
    dropped: usize,
}

impl Capture {
    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > MAX_CAPTURE_BYTES + MAX_CAPTURE_BYTES / 4 {
            let keep_head = MAX_CAPTURE_BYTES / 2;
            let cut = self.bytes.len() - MAX_CAPTURE_BYTES;
            self.bytes.drain(keep_head..keep_head + cut);
            self.dropped += cut;
        }
    }

    fn text(&self) -> String {
        if self.dropped == 0 {
            return clean(&self.bytes);
        }
        let half = MAX_CAPTURE_BYTES / 2;
        let head = &self.bytes[..half.min(self.bytes.len())];
        let tail = &self.bytes[half.min(self.bytes.len())..];
        format!(
            "{}\n[{} bytes of output dropped]\n{}",
            clean(head),
            self.dropped,
            clean(tail)
        )
    }
}

/// Streams `capture.bytes[from..to]` as live output, without marker lines.
fn send_progress(ctx: &ToolContext, capture: &Capture, from: usize, to: usize, id: &str) {
    let Some(progress) = &ctx.progress else {
        return;
    };
    if capture.dropped != 0 || from >= to {
        return;
    }
    let text: String = clean(&capture.bytes[from..to])
        .split_inclusive('\n')
        .filter(|l| !l.contains(id))
        .collect();
    if !text.is_empty() {
        let _ = progress.send(text);
    }
}

/// Runs one command in `shell`.
async fn run_command(
    shell: &mut Shell,
    command: &str,
    timeout: Duration,
    ctx: &ToolContext,
) -> Result<(String, End), ToolError> {
    let id = nonce();
    let script = shell.script_dir.join(format!("cmd-{id}.sh"));
    let mut body = command.to_owned();
    if !body.ends_with('\n') {
        body.push('\n');
    }
    write_script(&script, body).await?;
    let script_arg = shell_quote(&script.to_string_lossy().replace('\\', "/"));
    // `pwd -P`, not `$PWD`: a command can assign `PWD` without moving, and a symlinked
    // directory must be reported where it really is (it becomes the next permission target).
    // Aliases are removed and alias expansion turned off before every command: an alias made
    // by one call would change what a later, harmless-looking command line runs, and the
    // permission engine checks each command line on its own.
    let line = format!(
        " {NO_ALIASES} printf '__MANTHAN_%s_START__\\n' {id}; . {script_arg} < /dev/null; \
         __manthan_rc=$?; printf '__MANTHAN_%s_END__ %s %s\\n' {id} \"$__manthan_rc\" \
         \"$(pwd -P 2>/dev/null)\"\n"
    );
    shell.pending.clear();
    shell.send(&line)?;

    let start = format!("__MANTHAN_{id}_START__");
    let end = format!("__MANTHAN_{id}_END__ ");
    let deadline = Instant::now() + timeout;
    let mut started = false;
    let mut capture = Capture::default();
    let mut sent_upto = 0usize;
    let result = loop {
        if !started && let Some(pos) = find(&shell.pending, start.as_bytes()) {
            let after = pos + start.len();
            if let Some(nl) = shell.pending[after..].iter().position(|&b| b == b'\n') {
                let rest = shell.pending.split_off(after + nl + 1);
                shell.pending.clear();
                started = true;
                capture.push(&rest);
            }
        }
        if started {
            // The end marker sits near the end of what was read; search only the tail.
            let from = capture.bytes.len().saturating_sub(64 * 1024);
            if let Some(rel) = find(&capture.bytes[from..], end.as_bytes()) {
                let pos = from + rel;
                let after = pos + end.len();
                if let Some(nl) = capture.bytes[after..].iter().position(|&b| b == b'\n') {
                    let tail = String::from_utf8_lossy(&capture.bytes[after..after + nl])
                        .trim_end_matches('\r')
                        .to_owned();
                    shell.pending = capture.bytes.split_off(after + nl + 1);
                    capture.bytes.truncate(pos);
                    // The last lines may have come in the same read as the marker.
                    send_progress(ctx, &capture, sent_upto, capture.bytes.len(), &id);
                    let (code, cwd) = tail.split_once(' ').unwrap_or((tail.as_str(), ""));
                    break End::Done {
                        code: code.trim().parse().unwrap_or(-1),
                        cwd: (!cwd.is_empty()).then(|| PathBuf::from(cwd)),
                    };
                }
            }
            // Live output: complete lines that are not the marker.
            if ctx.progress.is_some()
                && capture.dropped == 0
                && let Some(nl) = capture.bytes[sent_upto..].iter().rposition(|&b| b == b'\n')
            {
                let upto = sent_upto + nl + 1;
                send_progress(ctx, &capture, sent_upto, upto, &id);
                sent_upto = upto;
            }
        }
        let next = tokio::select! {
            () = ctx.cancel.cancelled() => {
                let _ = tokio::fs::remove_file(&script).await;
                return Err(ToolError::Cancelled);
            }
            r = tokio::time::timeout_at(deadline, shell.rx.recv()) => r,
        };
        match next {
            Ok(Some(chunk)) => {
                if started {
                    capture.push(&chunk);
                } else {
                    shell.pending.extend_from_slice(&chunk);
                }
            }
            Ok(None) => break End::ShellExited,
            Err(_) => break End::TimedOut(timeout),
        }
    };
    let _ = tokio::fs::remove_file(&script).await;
    if !started {
        // The shell died before the command began: show whatever it printed.
        capture.push(&std::mem::take(&mut shell.pending));
    }
    let text = capture.text();
    Ok((text, result))
}

/// Writes a command script, owner-only (it may hold secrets the command line names).
async fn write_script(path: &Path, body: String) -> Result<(), ToolError> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut file = open_new_private(&path)?;
        file.write_all(body.as_bytes())
    })
    .await
    .map_err(|e| ToolError::Internal(format!("cannot write the command script: {e}")))?
    .map_err(|e| ToolError::Internal(format!("cannot write the command script: {e}")))
}

/// The directory the shell reported, as the session sees it: inside the project it is
/// rebased onto `project_root` as configured (which may itself contain a symlink).
fn session_path(physical: PathBuf, ctx: &ToolContext) -> PathBuf {
    match std::fs::canonicalize(&ctx.project_root) {
        Ok(root) => match physical.strip_prefix(&root) {
            Ok(rel) if rel.as_os_str().is_empty() => ctx.project_root.clone(),
            Ok(rel) => ctx.project_root.join(rel),
            Err(_) => physical,
        },
        Err(_) => physical,
    }
}

/// Removes every alias and turns alias expansion off (`shopt` in bash, `setopt` in zsh; the
/// other shells only have `unalias`). `\\unalias` so that an alias named `unalias` cannot
/// stop it; none of these is a special builtin, so a missing one does not abort the line.
const NO_ALIASES: &str = "\\unalias -a 2>/dev/null; \\shopt -u expand_aliases 2>/dev/null; \
                          \\setopt NO_ALIASES 2>/dev/null;";

/// Per-thread shell state.
#[derive(Default)]
struct ThreadShell {
    shell: Option<Shell>,
}

/// The `bash` tool. One shell per thread, started on first use.
#[derive(Default)]
pub struct BashTool {
    shells: Mutex<HashMap<ThreadId, Arc<tokio::sync::Mutex<ThreadShell>>>>,
    cwds: Mutex<HashMap<ThreadId, PathBuf>>,
}

impl std::fmt::Debug for BashTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BashTool").finish_non_exhaustive()
    }
}

impl BashTool {
    /// A `bash` tool with no shells yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The directory the thread's shell is in (its last known one, else the session's).
    pub fn cwd(&self, ctx: &ToolContext) -> PathBuf {
        self.cwds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&ctx.thread_id)
            .cloned()
            .unwrap_or_else(|| paths::normalize(&ctx.cwd))
    }

    /// Stops the thread's shell, if any (the next call starts a new one).
    pub async fn close(&self, thread: &ThreadId) {
        let slot = self
            .shells
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(thread);
        if let Some(slot) = slot {
            slot.lock().await.shell = None;
        }
    }

    fn slot(&self, thread: &ThreadId) -> Arc<tokio::sync::Mutex<ThreadShell>> {
        Arc::clone(
            self.shells
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(*thread)
                .or_default(),
        )
    }

    fn set_cwd(&self, thread: &ThreadId, cwd: PathBuf) {
        self.cwds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(*thread, cwd);
    }
}

/// Stops a shell that was started under another sandbox than this call asks for, and returns
/// the note for the model.
fn drop_if_sandbox_changed(guard: &mut ThreadShell, ctx: &ToolContext) -> Option<&'static str> {
    let changed = guard
        .shell
        .as_ref()
        .is_some_and(|sh| !same_sandbox(sh.sandbox.as_ref(), ctx.sandbox.as_ref()));
    if !changed {
        return None;
    }
    guard.shell = None;
    Some(if ctx.sandbox.is_some() {
        "\n[The shell restarted inside the sandbox; exported variables and functions from \
         earlier commands are gone.]"
    } else {
        "\n[The shell restarted outside the sandbox; exported variables and functions from \
         earlier commands are gone.]"
    })
}

impl BashTool {
    /// Starts the thread's shell (in the sandbox when the context has one). `Ok(Err(output))`
    /// is the answer for the model when the sandbox cannot start it.
    async fn start_shell(
        &self,
        program: &str,
        ctx: &ToolContext,
    ) -> Result<Result<Shell, ToolOutput>, ToolError> {
        let mut cwd = self.cwd(ctx);
        if !cwd.is_dir() {
            cwd = paths::normalize(&ctx.cwd);
        }
        let started = tokio::select! {
            () = ctx.cancel.cancelled() => return Err(ToolError::Cancelled),
            s = Shell::start(
                program,
                &cwd,
                ctx.spill_dir.join("bash"),
                &ctx.config.bash_env_remove,
                ctx.sandbox.as_ref(),
            ) => s,
        };
        match started {
            Ok(shell) => {
                self.set_cwd(&ctx.thread_id, cwd);
                Ok(Ok(shell))
            }
            Err(StartError::Tool(e)) => Err(e),
            Err(StartError::Sandbox(e)) => Ok(Err(model_error(format!(
                "The command did not run: the shell could not start in the sandbox.\n{}: {e}]",
                blocked::MARKER
            )))),
        }
    }
}

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &'static str {
        "bash"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        input::schema::<BashInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Execute
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: BashInput = input::parse("bash", input)?;
        Ok(PermissionTarget::Command {
            command: input.command,
            cwd: self.cwd(ctx),
        })
    }

    async fn preview(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<Option<ApprovalDetail>, ToolError> {
        let input: BashInput = input::parse("bash", input)?;
        Ok(Some(ApprovalDetail::Command {
            command: input.command,
            cwd: self.cwd(ctx),
        }))
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let input: BashInput = input::parse("bash", &input)?;
        if input.command.trim().is_empty() {
            return Err(ToolError::InvalidInput("bash: command is empty".to_owned()));
        }
        let program = match shell_program(ctx.config.shell.as_deref()) {
            Ok(p) => p,
            Err(msg) => return Ok(model_error(msg)),
        };
        let max = ctx.config.bash_max_timeout_secs.max(1);
        let secs = match input.timeout_secs {
            Some(0) | None => ctx.config.bash_timeout_secs,
            Some(s) => s,
        }
        .clamp(1, max);
        let timeout = Duration::from_secs(secs);

        let slot = self.slot(&ctx.thread_id);
        let mut guard = slot.lock().await;
        let mut notes = String::new();
        if let Some(note) = drop_if_sandbox_changed(&mut guard, &ctx) {
            notes.push_str(note);
        }
        if guard.shell.is_none() {
            match self.start_shell(&program, &ctx).await? {
                Ok(started) => guard.shell = Some(started),
                Err(refused) => return Ok(refused),
            }
        }
        let before = self.cwd(&ctx);
        let Some(shell) = guard.shell.as_mut() else {
            return Err(ToolError::Internal("no shell".to_owned()));
        };
        let refused_before = ctx.sandbox.as_ref().map_or(0, |sb| sb.refused().len());
        let outcome = run_command(shell, &input.command, timeout, &ctx).await;
        let (text, end) = match outcome {
            Ok(v) => v,
            Err(e) => {
                // Cancelled or broken: never reuse a shell in an unknown state.
                guard.shell = None;
                return Err(e);
            }
        };
        let is_error = match end {
            End::Done { code, cwd } => {
                if let Some(cwd) = cwd.map(|c| session_path(c, &ctx)) {
                    if cwd != before {
                        let _ = write!(notes, "\n[cwd is now {}]", paths::display(&cwd, &ctx));
                    }
                    self.set_cwd(&ctx.thread_id, cwd);
                }
                if code != 0 {
                    let _ = write!(notes, "\n[exit code {code}]");
                }
                let blocked = ctx.sandbox.as_ref().and_then(|sb| {
                    let refused = sb.refused();
                    let new = refused
                        .get(refused_before.min(refused.len())..)
                        .unwrap_or_default();
                    blocked::detect(&text, code, sb.mechanism(), new)
                });
                if let Some(b) = &blocked {
                    let _ = write!(notes, "\n{}", b.marker());
                }
                code != 0 || blocked.is_some()
            }
            End::ShellExited => {
                guard.shell = None;
                let _ = write!(
                    notes,
                    "\n[The shell exited; the next command starts a new shell in {}.]",
                    paths::display_dir(&before, &ctx)
                );
                true
            }
            End::TimedOut(after) => {
                guard.shell = None;
                let _ = write!(
                    notes,
                    "\n[Stopped after {}s (timeout). The shell was restarted; the next command \
                     runs in {}. Use a longer timeout_secs (at most {max}) or run it in the \
                     background.]",
                    after.as_secs(),
                    paths::display_dir(&before, &ctx)
                );
                true
            }
        };
        let mut out = text.trim_end_matches(['\n', '\r']).to_owned();
        if out.trim().is_empty() && notes.is_empty() {
            "(no output)".clone_into(&mut out);
        }
        out.push_str(&notes);
        finish(out.trim_start_matches('\n').to_owned(), is_error, &ctx)
    }
}
