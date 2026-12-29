//! Where the loop runs hooks (`docs/specs/agent-extensions.md` § Hooks): the nine events, a
//! `hook_completed` event per hook run, and what their answers change.
//!
//! The engine only knows [`HookRunner`]; which hooks exist and how they run (commands, HTTP,
//! the sandbox) is the runner's business. Nothing runs unless `[hooks] enabled` is on and the
//! agent was given a runner ([`CoreAgent::with_hooks`]).

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use manthan_agent_protocol::{Event, ToolCall, ToolOutput, UserInput};
use manthan_extensibility::hooks::{
    HookEventData, HookInput, HookOutcome, HookPermission, HookRunner,
};
use manthan_store::ProjectKey;

use crate::CoreAgent;
use crate::thread::{Inner, Shared, ThreadState};

/// How long a thread waits for the user before the `Notification` hook says so.
pub(crate) const IDLE_NOTIFY: Duration = Duration::from_secs(60);

impl CoreAgent {
    /// Runs hooks through `runner` (still only when `[hooks] enabled` is on).
    #[must_use]
    pub fn with_hooks(self, runner: Arc<dyn HookRunner>) -> Self {
        let mut shared = Shared::clone(&self.shared);
        shared.hooks = Some(runner);
        Self {
            shared: Arc::new(shared),
        }
    }
}

/// What hooks keep per thread.
#[derive(Debug, Default)]
pub(crate) struct ThreadHooks {
    /// `SessionStart` runs before the next work, with this source.
    pending_start: Option<&'static str>,
    /// Context from hooks, added to the next user message.
    context: Vec<String>,
    /// A `Stop` hook blocked during this turn (`stop_hook_active` for the next one).
    stop_active: bool,
    /// A hook answered `continue: false`: the turn ends after the current step.
    stop_turn: Option<String>,
}

impl ThreadHooks {
    /// A thread just opened: `SessionStart` runs before its first work.
    pub(crate) fn new(resumed: bool) -> Self {
        Self {
            pending_start: Some(if resumed { "resume" } else { "startup" }),
            ..Self::default()
        }
    }
}

fn runner(inner: &Inner) -> Option<&Arc<dyn HookRunner>> {
    if !inner.deps().config.hooks.enabled {
        return None;
    }
    inner.shared.hooks.as_ref()
}

/// Whether any hook of `event`'s kind would run.
fn wants(inner: &Inner, event: &HookEventData) -> bool {
    runner(inner).is_some_and(|r| r.wants(event.name()))
}

/// Runs the hooks of `event` and reports each run. `None` when no hook wants the event.
pub(crate) async fn fire(inner: &Inner, event: HookEventData) -> Option<HookOutcome> {
    let runner = Arc::clone(runner(inner)?);
    let name = event.name();
    if !runner.wants(name) {
        return None;
    }
    let project = ProjectKey::for_root(&inner.project_root);
    let input = HookInput {
        session_id: inner.id.to_string(),
        transcript_path: inner.deps().home.transcript_file(&project, inner.id),
        cwd: inner.cwd.clone(),
        permission_mode: inner.control().mode,
        event,
    };
    let outcome = runner.run(input).await;
    for run in &outcome.runs {
        inner.events.emit(Event::HookCompleted {
            event: name,
            name: run.name.clone(),
            status: run.status,
            message: (!run.text.is_empty()).then(|| run.text.clone()),
            duration_ms: run.duration_ms,
        });
    }
    for message in &outcome.system_messages {
        inner.warn(format!("hook: {message}"));
    }
    Some(outcome)
}

fn tagged(event: &str, text: &str) -> String {
    format!(
        "<hook-context event=\"{event}\">\n{}\n</hook-context>",
        text.trim_end()
    )
}

fn keep_context(state: &mut ThreadState, event: &str, outcome: &HookOutcome) {
    for text in &outcome.additional_context {
        if !text.trim().is_empty() {
            state.hooks.context.push(tagged(event, text));
        }
    }
}

/// Context from hooks for the user message being recorded (taken once).
pub(crate) fn take_context(state: &mut ThreadState) -> Vec<String> {
    std::mem::take(&mut state.hooks.context)
}

/// Before any work: the pending `SessionStart`.
pub(crate) async fn before_work(inner: &Inner, state: &mut ThreadState) {
    let Some(source) = state.hooks.pending_start.take() else {
        return;
    };
    let event = HookEventData::SessionStart {
        source: source.to_owned(),
    };
    if let Some(outcome) = fire(inner, event).await {
        keep_context(state, "SessionStart", &outcome);
    }
}

/// `SessionStart` runs again before the next work (after `/clear` or a compaction).
pub(crate) fn restart(state: &mut ThreadState, source: &'static str) {
    state.hooks.pending_start = Some(source);
}

/// `UserPromptSubmit`. `Err(reason)`: the prompt is dropped. Also starts a new turn's state.
pub(crate) async fn prompt(
    inner: &Inner,
    state: &mut ThreadState,
    user: &UserInput,
) -> Result<(), String> {
    state.hooks.stop_active = false;
    state.hooks.stop_turn = None;
    let event = HookEventData::UserPromptSubmit {
        prompt: crate::input::text_of(&user.content),
    };
    let Some(outcome) = fire(inner, event).await else {
        return Ok(());
    };
    if let Some(reason) = outcome.blocked.clone().or_else(|| outcome.stop.clone()) {
        return Err(reason);
    }
    keep_context(state, "UserPromptSubmit", &outcome);
    Ok(())
}

/// What `PreToolUse` hooks decided for one call.
pub(crate) struct PreTool {
    /// The input to check and run (changed by a hook's `updatedInput`).
    pub input: serde_json::Value,
    /// The call does not run; this is the answer to the model.
    pub answer: Option<ToolOutput>,
    /// The hooks' allow or ask, for the permission engine's check order.
    pub verdict: Option<manthan_permissions::HookVerdict>,
    /// Shown to the model next to the result.
    pub note: Option<String>,
}

/// `PreToolUse`, before the permission check.
pub(crate) async fn pre_tool(inner: &Inner, state: &mut ThreadState, call: &ToolCall) -> PreTool {
    let mut out = PreTool {
        input: call.input.clone(),
        answer: None,
        verdict: None,
        note: None,
    };
    let event = HookEventData::PreToolUse {
        tool_name: call.tool.clone(),
        tool_input: call.input.clone(),
        tool_use_id: call.call_id.to_string(),
    };
    let Some(outcome) = fire(inner, event).await else {
        return out;
    };
    if let Some(reason) = &outcome.stop {
        state.hooks.stop_turn = Some(reason.clone());
    }
    let answered: Vec<String> = outcome
        .runs
        .iter()
        .filter(|r| r.output.is_some())
        .map(|r| r.name.clone())
        .collect();
    match outcome.permission {
        Some((HookPermission::Deny, reason)) => {
            let reason = reason
                .or(outcome.blocked)
                .unwrap_or_else(|| "a hook denied this call".to_owned());
            out.answer = Some(ToolOutput {
                content: format!("Blocked by a hook: {reason}"),
                is_error: true,
                truncation: None,
                images: Vec::new(),
            });
            return out;
        }
        Some((permission, reason)) => {
            out.verdict = Some(verdict(permission, reason, answered));
        }
        None => {}
    }
    if let Some(input) = outcome.updated_input {
        if input.is_object() {
            out.note = Some(format!(
                "Note: a hook changed the input before it ran, to: {input}"
            ));
            out.input = input;
        } else {
            inner.warn("a hook's updatedInput was not a JSON object; the original input is used");
        }
    }
    out
}

/// The hooks' answer in the permission engine's terms (a deny never gets here: the call is
/// answered at once). The engine places it in its check order: an `ask` prompts even where a
/// rule allows, an `allow` only skips what the engine says it may.
fn verdict(
    permission: HookPermission,
    reason: Option<String>,
    hooks: Vec<String>,
) -> manthan_permissions::HookVerdict {
    manthan_permissions::HookVerdict {
        permission: match permission {
            HookPermission::Deny => manthan_permissions::HookPermission::Deny,
            HookPermission::Ask => manthan_permissions::HookPermission::Ask,
            HookPermission::Allow => manthan_permissions::HookPermission::Allow,
        },
        reason,
        hooks,
    }
}

/// `PostToolUse`, before the model sees the result: a block or context is added to it.
pub(crate) async fn post_tool(
    inner: &Inner,
    state: &mut ThreadState,
    call: &ToolCall,
    output: &mut ToolOutput,
) {
    let event = HookEventData::PostToolUse {
        tool_name: call.tool.clone(),
        tool_input: call.input.clone(),
        tool_response: serde_json::json!({
            "content": output.content,
            "is_error": output.is_error,
        }),
        tool_use_id: call.call_id.to_string(),
    };
    let Some(outcome) = fire(inner, event).await else {
        return;
    };
    if let Some(reason) = &outcome.stop {
        state.hooks.stop_turn = Some(reason.clone());
    }
    if let Some(reason) = &outcome.blocked {
        output.content.push_str("\n\n");
        output
            .content
            .push_str(&tagged("PostToolUse", &format!("Blocked: {reason}")));
    }
    for text in &outcome.additional_context {
        output.content.push_str("\n\n");
        output.content.push_str(&tagged("PostToolUse", text));
    }
}

/// A hook answered `continue: false` during this step: the reason, once.
pub(crate) fn stopped(state: &mut ThreadState) -> Option<String> {
    state.hooks.stop_turn.take()
}

/// `Stop` (or `SubagentStop` for a subagent's thread). `Some(reason)`: the turn goes on with
/// the reason as a new instruction.
pub(crate) async fn stop(inner: &Inner, state: &mut ThreadState, subagent: bool) -> Option<String> {
    let active = state.hooks.stop_active;
    let event = if subagent {
        HookEventData::SubagentStop {
            stop_hook_active: active,
        }
    } else {
        HookEventData::Stop {
            stop_hook_active: active,
        }
    };
    let outcome = fire(inner, event).await?;
    if outcome.stop.is_some() {
        return None;
    }
    let reason = outcome.blocked?;
    state.hooks.stop_active = true;
    Some(reason)
}

/// The instruction a `Stop` block sends back to the model.
pub(crate) fn stop_instruction(reason: &str) -> UserInput {
    UserInput {
        content: vec![manthan_agent_protocol::UserContent::Text {
            text: tagged("Stop", &format!("Do not stop yet: {reason}")),
        }],
    }
}

/// `PreCompact`.
pub(crate) async fn pre_compact(inner: &Inner, trigger: &str, instructions: Option<&str>) {
    let event = HookEventData::PreCompact {
        trigger: trigger.to_owned(),
        custom_instructions: instructions.map(str::to_owned),
    };
    let _ = fire(inner, event).await;
}

/// `SessionEnd`.
pub(crate) async fn session_end(inner: &Inner, reason: &str) {
    let event = HookEventData::SessionEnd {
        reason: reason.to_owned(),
    };
    let _ = fire(inner, event).await;
}

/// `main`, with the `Notification` hook for `message` running alongside; returns when `main`
/// does (a hook still running then is stopped).
pub(crate) async fn notifying<T>(
    inner: &Inner,
    message: String,
    main: impl Future<Output = T>,
) -> T {
    let event = HookEventData::Notification { message };
    if !wants(inner, &event) {
        return main.await;
    }
    let side = fire(inner, event);
    tokio::pin!(main);
    tokio::pin!(side);
    let mut side_done = false;
    loop {
        tokio::select! {
            biased;
            // The hook starts first, so a quick answer does not cancel it before it ran.
            _ = &mut side, if !side_done => side_done = true,
            out = &mut main => return out,
        }
    }
}

/// The thread went idle after work number `works`: if nothing happens for [`IDLE_NOTIFY`],
/// the `Notification` hook says the agent waits.
pub(crate) fn watch_idle(inner: &Arc<Inner>, works: u64) {
    let probe = HookEventData::Notification {
        message: String::new(),
    };
    if !wants(inner, &probe) {
        return;
    }
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        tokio::time::sleep(IDLE_NOTIFY).await;
        let still_idle = {
            let control = inner.control();
            !control.closed && control.running.is_none() && control.works == works
        };
        if still_idle {
            let message = "Manthan is waiting for your input".to_owned();
            let _ = fire(&inner, HookEventData::Notification { message }).await;
        }
    });
}

/// Runs command hooks inside the sandbox, with the policy `bash` commands get.
pub struct SandboxWrapper {
    sandbox: Arc<dyn manthan_sandbox::Sandbox>,
    policy: manthan_sandbox::SandboxPolicy,
    proxy: Option<manthan_sandbox::ProxyHandle>,
}

impl SandboxWrapper {
    /// Hooks run through `sandbox` under `policy` (with the egress `proxy` when it uses one).
    #[must_use]
    pub fn new(
        sandbox: Arc<dyn manthan_sandbox::Sandbox>,
        policy: manthan_sandbox::SandboxPolicy,
        proxy: Option<manthan_sandbox::ProxyHandle>,
    ) -> Self {
        Self {
            sandbox,
            policy,
            proxy,
        }
    }
}

impl manthan_extensibility::hooks::CommandWrapper for SandboxWrapper {
    fn wrap(
        &self,
        command: manthan_extensibility::hooks::HookCommand,
    ) -> Result<manthan_extensibility::hooks::HookCommand, String> {
        let spec = manthan_sandbox::CommandSpec {
            program: command.program,
            args: command.args,
            cwd: command.cwd,
            env: command.env,
            clear_env: command.clear_env,
        };
        let wrapped = self
            .sandbox
            .wrap(spec, &self.policy, self.proxy.as_ref())
            .map_err(|e| e.to_string())?;
        Ok(manthan_extensibility::hooks::HookCommand {
            program: wrapped.program,
            args: wrapped.args,
            cwd: wrapped.cwd,
            env: wrapped.env,
            env_remove: command.env_remove,
            clear_env: wrapped.clear_env,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_answers_map_to_engine_verdicts() {
        let v = verdict(
            HookPermission::Ask,
            Some("check".into()),
            vec!["lint".into()],
        );
        assert_eq!(v.permission, manthan_permissions::HookPermission::Ask);
        assert_eq!(v.reason.as_deref(), Some("check"));
        assert_eq!(v.hooks, ["lint"]);
        let v = verdict(HookPermission::Allow, None, Vec::new());
        assert_eq!(v.permission, manthan_permissions::HookPermission::Allow);
    }

    #[test]
    fn context_is_tagged_and_trimmed() {
        assert_eq!(
            tagged("SessionStart", "branch main\n"),
            "<hook-context event=\"SessionStart\">\nbranch main\n</hook-context>"
        );
        let resumed = ThreadHooks::new(true);
        assert_eq!(resumed.pending_start, Some("resume"));
        assert_eq!(ThreadHooks::new(false).pending_start, Some("startup"));
    }
}
