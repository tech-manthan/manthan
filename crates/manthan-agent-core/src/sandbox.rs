//! The session's OS sandbox in the loop: tools get it in their context, and when it blocked a
//! `bash` command the user may run that command once outside it (`sandbox.allowUnsandboxedCommands`).
//!
//! The client prepares the sandbox when the session starts
//! (`manthan_sandbox::session::SessionSandbox::prepare`) and hands it over with
//! [`CoreAgent::with_sandbox`]; the same sandbox confines hook commands ([`hook_wrapper`]) and
//! stdio MCP servers ([`crate::mcp::SandboxProcessWrapper`]).

use std::sync::Arc;

use manthan_agent_protocol::{
    AgentError, ApprovalDecision, PermissionTarget, ToolCall, ToolOutput,
};
use manthan_permissions::AskPrompt;
use manthan_sandbox::CommandSandbox;
use manthan_sandbox::session::{
    SessionSandbox, SessionSettings, may_offer_unsandboxed, unsandboxed_question,
};
use manthan_tools::Tool;
use tokio_util::sync::CancellationToken;

use crate::CoreAgent;
use crate::thread::{Inner, Shared, ThreadState};
use crate::turn::TurnCtx;

/// The session's sandbox and its settings.
#[derive(Debug, Clone)]
pub struct SandboxSetup {
    /// What `SessionSandbox::prepare` gave.
    pub session: SessionSandbox,
    /// The merged `sandbox` settings.
    pub settings: SessionSettings,
}

impl CoreAgent {
    /// Tools run their commands in `session`'s sandbox (when it has one).
    #[must_use]
    pub fn with_sandbox(self, session: SessionSandbox, settings: SessionSettings) -> Self {
        let mut shared = Shared::clone(&self.shared);
        if let Some(sandbox) = &session.sandbox {
            let wrapper: Arc<dyn manthan_media::CommandWrapper> =
                Arc::new(MediaWrapper(Arc::clone(sandbox)));
            shared.media = crate::media::MediaService::new(
                &shared.deps.config,
                shared.deps.home.root(),
                &shared.deps.providers,
            )
            .map(|m| Arc::new(m.sandboxed(wrapper)));
        }
        shared.sandbox = Some(Arc::new(SandboxSetup { session, settings }));
        Self {
            shared: Arc::new(shared),
        }
    }
}

/// What `ToolContext::sandbox` gets.
pub(crate) fn command_sandbox(inner: &Inner) -> Option<Arc<CommandSandbox>> {
    inner
        .shared
        .sandbox
        .as_ref()
        .and_then(|s| s.session.sandbox.clone())
}

/// Runs hook commands in the session's sandbox, with the policy and proxy `bash` gets.
#[derive(Debug, Clone)]
pub struct SessionHookWrapper(pub Arc<CommandSandbox>);

impl manthan_extensibility::hooks::CommandWrapper for SessionHookWrapper {
    fn wrap(
        &self,
        command: manthan_extensibility::hooks::HookCommand,
    ) -> Result<manthan_extensibility::hooks::HookCommand, String> {
        let wrapped = self
            .0
            .wrap(manthan_sandbox::CommandSpec {
                program: command.program,
                args: command.args,
                cwd: command.cwd,
                env: command.env,
                clear_env: command.clear_env,
            })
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

/// Runs the media pipeline's programs (ffmpeg, whisper-cli) in the session's sandbox.
#[derive(Debug, Clone)]
pub struct MediaWrapper(pub Arc<CommandSandbox>);

impl manthan_media::CommandWrapper for MediaWrapper {
    fn wrap(&self, call: manthan_media::ProgramCall) -> Result<manthan_media::ProgramCall, String> {
        let cwd = match &call.cwd {
            Some(c) => c.clone(),
            None => std::env::current_dir().map_err(|e| e.to_string())?,
        };
        let wrapped = self
            .0
            .wrap(manthan_sandbox::CommandSpec {
                program: call.program.to_string_lossy().into_owned(),
                args: call
                    .args
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
                cwd,
                env: std::collections::BTreeMap::new(),
                clear_env: false,
            })
            .map_err(|e| e.to_string())?;
        // The media runner takes no environment: what the sandbox sets goes through `env`.
        let (program, mut args): (std::path::PathBuf, Vec<std::ffi::OsString>) =
            if wrapped.env.is_empty() || cfg!(windows) {
                (wrapped.program.into(), Vec::new())
            } else {
                let mut a: Vec<std::ffi::OsString> = wrapped
                    .env
                    .iter()
                    .map(|(k, v)| format!("{k}={v}").into())
                    .collect();
                a.push(wrapped.program.into());
                ("env".into(), a)
            };
        args.extend(wrapped.args.into_iter().map(Into::into));
        Ok(manthan_media::ProgramCall {
            program,
            args,
            cwd: Some(wrapped.cwd),
            writable: call.writable,
        })
    }
}

/// Hook commands run in the same sandbox as `bash` (`None` when commands run unconfined).
#[must_use]
pub fn hook_wrapper(session: &SessionSandbox) -> Option<SessionHookWrapper> {
    session
        .sandbox
        .as_ref()
        .map(|s| SessionHookWrapper(Arc::clone(s)))
}

/// After a sandboxed `bash` call: when the sandbox blocked it and the settings allow it, asks
/// whether to run it outside, and does. `Ok(None)`: nothing to offer, or interrupted.
#[allow(clippy::too_many_arguments)] // the pieces of a call the approval prompt needs
pub(crate) async fn offer_unsandboxed(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    call: &ToolCall,
    tool: &Arc<dyn Tool>,
    input: serde_json::Value,
    output: &ToolOutput,
    cancel: &CancellationToken,
) -> Result<Option<ToolOutput>, AgentError> {
    let Some(setup) = &inner.shared.sandbox else {
        return Ok(None);
    };
    if !may_offer_unsandboxed(&setup.settings) || cancel.is_cancelled() {
        return Ok(None);
    }
    let Some(what) = manthan_sandbox::blocked::find(&output.content) else {
        return Ok(None);
    };
    let what = what.to_owned();
    let command = input["command"].as_str().unwrap_or_default().to_owned();
    let mut ctx = crate::turn::context_for(inner, state, &call.call_id, cancel);
    ctx.sandbox = None;
    let target = PermissionTarget::Command {
        command: command.clone(),
        cwd: inner.cwd.clone(),
    };
    let ask = AskPrompt {
        reason: unsandboxed_question(&command, &what),
        suggested_rules: Vec::new(),
    };
    let Some(decision) =
        crate::turn::ask_user(inner, state, turn, call, tool, &ctx, &target, ask, cancel).await?
    else {
        return Ok(None);
    };
    if let ApprovalDecision::Deny { .. } = decision {
        let mut kept = output.clone();
        kept.content
            .push_str("\n\nThe user chose not to run it outside the sandbox.");
        return Ok(Some(kept));
    }
    Ok(Some(match tool.run(input, ctx).await {
        Ok(mut out) => {
            out.content = format!(
                "Ran outside the sandbox, as the user allowed.\n\n{}",
                out.content
            );
            out
        }
        Err(e) => {
            manthan_tools::output::model_error(format!("bash failed outside the sandbox: {e}"))
        }
    }))
}
