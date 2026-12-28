//! Turning each hook's raw result into a [`HookRun`], and every run of one event into one
//! [`HookOutcome`].

use manthan_agent_protocol::{HookEventName, HookRunStatus};

use super::exec::Raw;
use super::{HookOutcome, HookOutput, HookPermission, HookRun};

/// Most characters of a hook's text kept in its [`HookRun`].
const MAX_TEXT: usize = 4_000;

/// Whether hooks of `event` can block anything.
#[must_use]
pub fn can_block(event: HookEventName) -> bool {
    matches!(
        event,
        HookEventName::UserPromptSubmit
            | HookEventName::PreToolUse
            | HookEventName::PostToolUse
            | HookEventName::Stop
            | HookEventName::SubagentStop
    )
}

/// Whether plain (non-JSON) stdout of a successful hook is context for the model.
fn plain_text_is_context(event: HookEventName) -> bool {
    matches!(
        event,
        HookEventName::UserPromptSubmit | HookEventName::SessionStart
    )
}

fn cut(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_TEXT {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(MAX_TEXT).collect();
    out.push('…');
    out
}

/// Parses stdout (or an HTTP body): a JSON object is a [`HookOutput`]; anything else is plain
/// text. `Err` for a JSON object with fields of the wrong type.
fn parse_output(text: &str) -> Result<Option<HookOutput>, String> {
    let trimmed = text.trim();
    if !trimmed.starts_with('{') {
        return Ok(None);
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(value @ serde_json::Value::Object(_)) => serde_json::from_value(value)
            .map(Some)
            .map_err(|e| format!("the hook's JSON answer is not valid: {e}")),
        _ => Ok(None),
    }
}

/// One finished hook, with what it said interpreted for `event`.
pub(crate) fn interpret(event: HookEventName, name: &str, raw: Raw, duration_ms: u64) -> HookRun {
    let run = |status, output, text: &str| HookRun {
        name: name.to_owned(),
        status,
        output,
        text: cut(text),
        duration_ms,
    };
    match raw {
        Raw::TimedOut => run(
            HookRunStatus::TimedOut,
            None,
            "the hook ran past its timeout and was stopped",
        ),
        Raw::Failed(message) => run(HookRunStatus::Failed, None, &message),
        Raw::Exited {
            code: Some(2),
            stderr,
            ..
        } => {
            let reason = if stderr.trim().is_empty() {
                "blocked by a hook (exit code 2)".to_owned()
            } else {
                stderr
            };
            let status = if can_block(event) {
                HookRunStatus::Blocked
            } else {
                HookRunStatus::Failed
            };
            run(status, None, &reason)
        }
        Raw::Exited {
            code: Some(0),
            stdout,
            ..
        }
        | Raw::Answered(stdout) => match parse_output(&stdout) {
            Ok(Some(output)) => {
                let status = if blocks(event, &output) {
                    HookRunStatus::Blocked
                } else {
                    HookRunStatus::Succeeded
                };
                run(status, Some(output), "")
            }
            Ok(None) => run(HookRunStatus::Succeeded, None, &stdout),
            Err(message) => run(HookRunStatus::Failed, None, &message),
        },
        Raw::Exited { code, stderr, .. } => {
            let mut message = match code {
                Some(code) => format!("exit code {code}"),
                None => "ended by a signal".to_owned(),
            };
            if !stderr.trim().is_empty() {
                message.push_str(": ");
                message.push_str(stderr.trim());
            }
            run(HookRunStatus::Failed, None, &message)
        }
    }
}

/// Whether a JSON answer stops the action of `event`.
fn blocks(event: HookEventName, output: &HookOutput) -> bool {
    if !can_block(event) {
        return false;
    }
    if output.decision.as_deref() == Some("block") {
        return true;
    }
    event == HookEventName::PreToolUse
        && specific(event, output).and_then(|s| s.permission_decision) == Some(HookPermission::Deny)
}

/// The event-specific block, when it names `event`.
fn specific(event: HookEventName, output: &HookOutput) -> Option<&super::HookSpecificOutput> {
    output
        .hook_specific_output
        .as_ref()
        .filter(|s| s.hook_event_name.is_none_or(|e| e == event))
}

const fn rank(p: HookPermission) -> u8 {
    match p {
        HookPermission::Allow => 0,
        HookPermission::Ask => 1,
        HookPermission::Deny => 2,
    }
}

/// Combines every run of one event, given in config order: any block blocks, `deny` beats
/// `ask` beats `allow`, contexts are joined in config order, the last `updatedInput` wins,
/// `continue: false` from any hook stops.
#[must_use]
pub fn combine(event: HookEventName, runs: Vec<HookRun>) -> HookOutcome {
    let mut out = HookOutcome::default();
    let mut blocks: Vec<String> = Vec::new();
    for run in &runs {
        match (&run.status, &run.output) {
            (HookRunStatus::Blocked, None) => blocks.push(run.text.clone()),
            (_, Some(output)) => apply(event, output, run, &mut out, &mut blocks),
            (HookRunStatus::Succeeded, None)
                if plain_text_is_context(event) && !run.text.is_empty() =>
            {
                out.additional_context.push(run.text.clone());
            }
            _ => {}
        }
    }
    if !blocks.is_empty() {
        out.blocked = Some(blocks.join("\n"));
        if event == HookEventName::PreToolUse
            && out
                .permission
                .as_ref()
                .is_none_or(|(p, _)| *p != HookPermission::Deny)
        {
            out.permission = Some((HookPermission::Deny, out.blocked.clone()));
        }
    }
    out.runs = runs;
    out
}

fn apply(
    event: HookEventName,
    output: &HookOutput,
    run: &HookRun,
    out: &mut HookOutcome,
    blocks: &mut Vec<String>,
) {
    if output.continue_ == Some(false) && out.stop.is_none() {
        out.stop = Some(
            output
                .stop_reason
                .clone()
                .unwrap_or_else(|| format!("stopped by the hook {}", run.name)),
        );
    }
    if let Some(message) = &output.system_message {
        out.system_messages.push(message.clone());
    }
    if can_block(event) && output.decision.as_deref() == Some("block") {
        blocks.push(
            output
                .reason
                .clone()
                .unwrap_or_else(|| format!("blocked by the hook {}", run.name)),
        );
    }
    if event == HookEventName::PreToolUse && output.decision.as_deref() == Some("approve") {
        merge_permission(out, HookPermission::Allow, output.reason.clone());
    }
    let Some(s) = output.hook_specific_output.as_ref() else {
        return;
    };
    if s.hook_event_name.is_some_and(|e| e != event) {
        out.system_messages.push(format!(
            "the hook {} answered for another event; its hookSpecificOutput was ignored",
            run.name
        ));
        return;
    }
    if event == HookEventName::PreToolUse {
        if let Some(p) = s.permission_decision {
            merge_permission(out, p, s.permission_decision_reason.clone());
            if p == HookPermission::Deny {
                blocks.push(
                    s.permission_decision_reason
                        .clone()
                        .unwrap_or_else(|| format!("denied by the hook {}", run.name)),
                );
            }
        }
        if let Some(input) = &s.updated_input {
            out.updated_input = Some(input.clone());
        }
    }
    if let Some(context) = &s.additional_context
        && matches!(
            event,
            HookEventName::UserPromptSubmit
                | HookEventName::SessionStart
                | HookEventName::PostToolUse
        )
        && !context.trim().is_empty()
    {
        out.additional_context.push(context.clone());
    }
}

fn merge_permission(out: &mut HookOutcome, p: HookPermission, reason: Option<String>) {
    let replace = out
        .permission
        .as_ref()
        .is_none_or(|(current, _)| rank(p) > rank(*current));
    if replace {
        out.permission = Some((p, reason));
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names, clippy::assert_is_empty)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn exited(code: i32, stdout: &str, stderr: &str) -> Raw {
        Raw::Exited {
            code: Some(code),
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }
    }

    fn run(event: HookEventName, raw: Raw) -> HookRun {
        interpret(event, "h", raw, 1)
    }

    #[test]
    fn exit_codes_map_to_statuses() {
        let e = HookEventName::PreToolUse;
        assert_eq!(run(e, exited(0, "", "")).status, HookRunStatus::Succeeded);
        let blocked = run(e, exited(2, "", "no rm please\n"));
        assert_eq!(blocked.status, HookRunStatus::Blocked);
        assert_eq!(blocked.text, "no rm please");
        let failed = run(e, exited(1, "", "boom"));
        assert_eq!(failed.status, HookRunStatus::Failed);
        assert_eq!(failed.text, "exit code 1: boom");
        assert_eq!(run(e, Raw::TimedOut).status, HookRunStatus::TimedOut);
        assert_eq!(
            run(e, Raw::Failed("x".into())).status,
            HookRunStatus::Failed
        );
        let signal = run(
            e,
            Raw::Exited {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
            },
        );
        assert_eq!(signal.text, "ended by a signal");
        // Exit 2 where nothing can be blocked: a failure shown to the user.
        let start = run(HookEventName::SessionStart, exited(2, "", "nope"));
        assert_eq!(start.status, HookRunStatus::Failed);
    }

    #[test]
    fn json_output_is_parsed_and_bad_json_fails() {
        let e = HookEventName::PostToolUse;
        let r = run(
            e,
            exited(0, r#"{"decision":"block","reason":"lint failed"}"#, ""),
        );
        assert_eq!(r.status, HookRunStatus::Blocked);
        assert_eq!(r.output.unwrap().reason.as_deref(), Some("lint failed"));
        let bad = run(e, exited(0, r#"{"continue": "yes"}"#, ""));
        assert_eq!(bad.status, HookRunStatus::Failed);
        assert!(bad.text.contains("not valid"), "{}", bad.text);
        // Not an object: plain text.
        let plain = run(e, exited(0, "[1,2]", ""));
        assert_eq!(plain.status, HookRunStatus::Succeeded);
        assert!(plain.output.is_none());
        // Unknown fields are ignored.
        let extra = run(e, exited(0, r#"{"somethingNew": 1}"#, ""));
        assert_eq!(extra.status, HookRunStatus::Succeeded);
    }

    #[test]
    fn long_text_is_cut() {
        let long = "x".repeat(MAX_TEXT + 10);
        let r = run(HookEventName::UserPromptSubmit, exited(0, &long, ""));
        assert_eq!(r.text.chars().count(), MAX_TEXT + 1);
    }

    #[test]
    fn pre_tool_use_combination() {
        let e = HookEventName::PreToolUse;
        let allow = run(
            e,
            exited(
                0,
                r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"command":"a"}}}"#,
                "",
            ),
        );
        let ask = run(
            e,
            exited(
                0,
                r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"check it","updatedInput":{"command":"b"}}}"#,
                "",
            ),
        );
        let out = combine(e, vec![allow.clone(), ask.clone()]);
        assert_eq!(
            out.permission,
            Some((HookPermission::Ask, Some("check it".into())))
        );
        assert_eq!(out.updated_input, Some(serde_json::json!({"command": "b"})));
        assert_eq!(out.blocked, None);
        // Order does not change who wins, only which input is last.
        let out = combine(e, vec![ask, allow.clone()]);
        assert_eq!(out.permission.unwrap().0, HookPermission::Ask);
        assert_eq!(out.updated_input, Some(serde_json::json!({"command": "a"})));
        let deny = run(
            e,
            exited(
                0,
                r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"never"}}"#,
                "",
            ),
        );
        assert_eq!(deny.status, HookRunStatus::Blocked);
        let out = combine(e, vec![allow.clone(), deny]);
        assert_eq!(
            out.permission,
            Some((HookPermission::Deny, Some("never".into())))
        );
        assert_eq!(out.blocked.as_deref(), Some("never"));
        // Exit 2 denies too.
        let out = combine(e, vec![allow, run(e, exited(2, "", "stop"))]);
        assert_eq!(
            out.permission,
            Some((HookPermission::Deny, Some("stop".into())))
        );
        // The legacy "approve" decision allows.
        let out = combine(e, vec![run(e, exited(0, r#"{"decision":"approve"}"#, ""))]);
        assert_eq!(out.permission.unwrap().0, HookPermission::Allow);
    }

    #[test]
    fn context_messages_and_stop() {
        let e = HookEventName::UserPromptSubmit;
        let a = run(e, exited(0, "plain context\n", ""));
        let b = run(
            e,
            exited(
                0,
                r#"{"systemMessage":"careful","hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"json context"}}"#,
                "",
            ),
        );
        let c = run(
            e,
            exited(0, r#"{"continue":false,"stopReason":"quota"}"#, ""),
        );
        let d = run(
            e,
            exited(0, r#"{"continue":false,"stopReason":"second"}"#, ""),
        );
        let out = combine(e, vec![a, b, c, d]);
        assert_eq!(
            out.additional_context,
            vec!["plain context", "json context"]
        );
        assert_eq!(out.system_messages, vec!["careful"]);
        assert_eq!(out.stop.as_deref(), Some("quota"));
        assert_eq!(out.blocked, None);
        assert_eq!(out.runs.len(), 4);
    }

    #[test]
    fn answers_for_other_events_are_ignored() {
        let e = HookEventName::PostToolUse;
        let r = run(
            e,
            exited(
                0,
                r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","additionalContext":"x"}}"#,
                "",
            ),
        );
        assert_eq!(r.status, HookRunStatus::Succeeded);
        let out = combine(e, vec![r]);
        assert!(out.additional_context.is_empty());
        assert_eq!(out.permission, None);
        assert_eq!(out.system_messages.len(), 1);
    }

    #[test]
    fn events_that_cannot_block_never_block() {
        for e in [
            HookEventName::SessionStart,
            HookEventName::Notification,
            HookEventName::PreCompact,
            HookEventName::SessionEnd,
        ] {
            let out = combine(
                e,
                vec![
                    run(e, exited(0, r#"{"decision":"block","reason":"x"}"#, "")),
                    run(e, exited(2, "", "nope")),
                ],
            );
            assert_eq!(out.blocked, None, "{e:?}");
            // Exit code 2 here is a failure the user sees in the hook's run.
            assert_eq!(out.runs[1].status, HookRunStatus::Failed, "{e:?}");
            assert_eq!(out.runs[1].text, "nope", "{e:?}");
        }
        let stop = combine(
            HookEventName::Stop,
            vec![run(
                HookEventName::Stop,
                exited(0, r#"{"decision":"block","reason":"run the tests"}"#, ""),
            )],
        );
        assert_eq!(stop.blocked.as_deref(), Some("run the tests"));
        // Plain output of a Stop hook is not context.
        let plain = combine(
            HookEventName::Stop,
            vec![run(HookEventName::Stop, exited(0, "hi", ""))],
        );
        assert!(plain.additional_context.is_empty());
    }
}
