//! `manthan exec "<task>"`: one turn without a terminal UI, for scripts and CI. Approvals come
//! from rules and flags only ([`crate::approval::ExecApprovalUi`]).
//!
//! Output (`--output`):
//! - `text`: the assistant's text on stdout, tool calls and warnings on stderr;
//! - `json`: one JSON object at the end (`thread_id`, `status`, `result`, `usage`, `error`,
//!   `items`);
//! - `stream-json`: one [`EventEnvelope`] per line as it happens.
//!
//! Exit code: 0 completed, 1 failed, 2 failed because the provider rejected the login or API
//! key (a configuration problem, like a missing login), 130 interrupted (Ctrl-C).

use std::future::Future;
use std::io::Write;

use futures::StreamExt;
use manthan_agent_core::Agent;
use manthan_agent_protocol::{
    AgentError, AgentErrorCode, Event, EventEnvelope, Item, ItemKind, Op, ThreadId, TurnStatus,
    UserContent, UserInput,
};
use serde_json::json;

use crate::CliError;
use crate::runtime::Runtime;
use crate::tui::format::tool_summary;

/// `--output`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum OutputFormat {
    /// Plain text.
    #[default]
    Text,
    /// One JSON object at the end.
    Json,
    /// One event per line.
    StreamJson,
}

/// The exit code for a turn status.
pub fn exit_code(status: TurnStatus) -> i32 {
    match status {
        TurnStatus::Completed => 0,
        TurnStatus::Interrupted => 130,
        TurnStatus::Failed | TurnStatus::InProgress => 1,
    }
}

/// The exit code for a turn that ended with `status` and `error`: as [`exit_code`], except
/// that a rejected login or API key is `2`, like a missing one (fix the setup, not the task).
pub fn turn_exit_code(status: TurnStatus, error: Option<&AgentError>) -> i32 {
    if status == TurnStatus::Failed && error.is_some_and(|e| e.code == AgentErrorCode::ProviderAuth)
    {
        return 2;
    }
    exit_code(status)
}

fn write_line(out: &mut dyn Write, text: &str) -> Result<(), CliError> {
    writeln!(out, "{text}")
        .and_then(|()| out.flush())
        .map_err(CliError::io("stdout"))
}

/// Runs `task` as one turn of a new thread (or of `resume`), writing to `out` / `err`.
/// `interrupt` resolving (Ctrl-C) interrupts the turn; the run still ends with its
/// `turn_completed`.
#[allow(clippy::too_many_lines)] // one event loop, then one output per format
pub async fn run(
    runtime: &Runtime,
    task: &str,
    resume: Option<ThreadId>,
    format: OutputFormat,
    out: &mut dyn Write,
    err: &mut dyn Write,
    interrupt: impl Future<Output = ()>,
) -> Result<i32, CliError> {
    let options = runtime.thread_options()?;
    let thread = match resume {
        Some(id) => runtime.agent.resume_thread(id, options).await?,
        None => runtime.agent.start_thread(options).await?,
    };
    for warning in &runtime.warnings {
        write_line(err, &format!("warning: {warning}"))?;
    }
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: UserInput {
                content: vec![UserContent::Text {
                    text: task.to_owned(),
                }],
            },
        })
        .await?;

    let mut interrupt = std::pin::pin!(interrupt);
    let mut interrupted = false;
    let mut items: Vec<Item> = Vec::new();
    let mut outcome = None;
    loop {
        let envelope = tokio::select! {
            envelope = events.next() => envelope,
            () = &mut interrupt, if !interrupted => {
                interrupted = true;
                thread.submit(Op::Interrupt).await?;
                continue;
            }
        };
        let Some(envelope) = envelope else { break };
        if format == OutputFormat::StreamJson {
            let line = serde_json::to_string(&envelope)
                .map_err(|e| CliError::Agent(format!("event: {e}")))?;
            write_line(out, &line)?;
        }
        if let Event::ItemCompleted { item } = &envelope.event {
            if format == OutputFormat::Text {
                show_text(item, out, err)?;
            }
            items.push(item.clone());
        }
        if format == OutputFormat::Text
            && let Event::Warning { message } = &envelope.event
        {
            write_line(err, &format!("warning: {message}"))?;
        }
        if let Event::TurnCompleted { .. } = &envelope.event {
            outcome = Some(envelope);
            break;
        }
    }
    let thread_id = thread.id();
    thread.shutdown().await?;
    let Some(EventEnvelope {
        event:
            Event::TurnCompleted {
                status,
                usage,
                error,
                ..
            },
        ..
    }) = outcome
    else {
        return Err(CliError::Agent(
            "the event stream ended before the turn did".into(),
        ));
    };
    match format {
        OutputFormat::Json => {
            let result = items.iter().rev().find_map(|item| match &item.kind {
                ItemKind::AssistantText { text } => Some(text.clone()),
                _ => None,
            });
            let value = json!({
                "thread_id": thread_id,
                "status": status,
                "result": result,
                "usage": usage,
                "error": error,
                "items": items,
            });
            write_line(out, &value.to_string())?;
        }
        OutputFormat::Text => {
            if let Some(error) = error
                .as_ref()
                .filter(|e| !printed_error(&items, &e.message))
            {
                write_line(err, &format!("error: {}", error.message))?;
            }
            if status == TurnStatus::Interrupted {
                write_line(err, "interrupted")?;
            }
        }
        OutputFormat::StreamJson => {}
    }
    Ok(turn_exit_code(status, error.as_ref()))
}

/// Whether `items` has an error item with `message`: [`show_text`] printed it as it came,
/// so the turn's own error (usually the same) is not printed again.
fn printed_error(items: &[Item], message: &str) -> bool {
    items
        .iter()
        .any(|item| matches!(&item.kind, ItemKind::Error { error } if error.message == message))
}

fn show_text(item: &Item, out: &mut dyn Write, err: &mut dyn Write) -> Result<(), CliError> {
    match &item.kind {
        ItemKind::AssistantText { text } => write_line(out, text),
        ItemKind::ToolCall(call) => {
            write_line(err, &format!("> {}", tool_summary(&call.tool, &call.input)))
        }
        ItemKind::ApprovalDecision(outcome) => match &outcome.decision {
            manthan_agent_protocol::ApprovalDecision::Deny { note } => write_line(
                err,
                &format!("  denied: {}", note.as_deref().unwrap_or("not allowed")),
            ),
            _ => Ok(()),
        },
        ItemKind::Error { error } => write_line(err, &format!("error: {}", error.message)),
        _ => Ok(()),
    }
}
