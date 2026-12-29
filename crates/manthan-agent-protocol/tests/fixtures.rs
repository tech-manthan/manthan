//! Round-trip tests against the JSON samples in `tests/fixtures/`, written to the shapes in
//! `docs/specs/agent-interfaces.md` § Protocol.
//!
//! Round trip = parse to the typed value, serialize back, compare as JSON values with `null`
//! and absent treated as equal. Every item kind, event kind, op, approval decision and
//! permission target appears at least once (checked below), so a renamed tag fails here.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use manthan_agent_protocol::{
    ApprovalDecision, Event, EventEnvelope, HookEventName, ItemKind, NetworkAccess, Op,
    PermissionTarget, SandboxMode, SandboxPolicy, Thread, Turn, UserContent,
};
use pretty_assertions::assert_eq;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn fixture(rel: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// Drops `null` object members.
fn normalize(v: Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, normalize(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(normalize).collect()),
        other => other,
    }
}

fn round_trip<T: DeserializeOwned + Serialize>(original: &Value, what: &str) -> T {
    let typed: T =
        serde_json::from_value(original.clone()).unwrap_or_else(|e| panic!("{what}: {e}"));
    let back = serde_json::to_value(&typed).expect("serialize");
    assert_eq!(normalize(back), normalize(original.clone()), "{what}");
    typed
}

fn tag(v: &impl Serialize) -> String {
    serde_json::to_value(v).expect("serialize")["type"]
        .as_str()
        .expect("tagged")
        .to_owned()
}

fn set(tags: &[&str]) -> BTreeSet<String> {
    tags.iter().map(|t| (*t).to_owned()).collect()
}

#[test]
fn thread_round_trips() {
    let v: Value = serde_json::from_str(&fixture("thread.json")).unwrap();
    let thread: Thread = round_trip(&v, "thread.json");
    assert!(thread.forked_from.is_some());
}

#[test]
fn turn_with_every_item_kind_round_trips() {
    let v: Value = serde_json::from_str(&fixture("turn.json")).unwrap();
    let turn: Turn = round_trip(&v, "turn.json");
    for item in &turn.items {
        assert_eq!(item.turn_id, turn.id);
    }
    let kinds: BTreeSet<String> = turn.items.iter().map(|i| tag(&i.kind)).collect();
    assert_eq!(
        kinds,
        set(&[
            "user_message",
            "assistant_text",
            "reasoning",
            "tool_call",
            "tool_result",
            "approval_request",
            "approval_decision",
            "error",
            "context_summary",
        ])
    );
    // The tag sits next to the common fields, not in a nested object.
    assert_eq!(v["items"][0]["type"], "user_message");
    assert!(matches!(turn.items[0].kind, ItemKind::UserMessage { .. }));
}

#[test]
fn every_event_kind_round_trips() {
    let mut kinds = BTreeSet::new();
    let mut deltas = BTreeSet::new();
    for (n, line) in fixture("events.jsonl").lines().enumerate() {
        let v: Value = serde_json::from_str(line).unwrap();
        let env: EventEnvelope = round_trip(&v, &format!("events.jsonl line {}", n + 1));
        assert_eq!(env.seq, n as u64, "seq without gaps");
        if let Event::ItemDelta { delta, .. } = &env.event {
            deltas.insert(tag(delta));
        }
        kinds.insert(tag(&env.event));
    }
    assert_eq!(
        kinds,
        set(&[
            "thread_started",
            "turn_started",
            "item_started",
            "item_delta",
            "item_completed",
            "approval_requested",
            "todos_updated",
            "token_usage",
            "compacted",
            "mode_changed",
            "model_changed",
            "warning",
            "hook_completed",
            "checkpoint_created",
            "rewound",
            "input_requested",
            "input_resolved",
            "subagent_started",
            "subagent_completed",
            "task_updated",
            "mcp_server_updated",
            "title_changed",
            "turn_completed",
        ])
    );
    assert_eq!(
        deltas,
        set(&["text", "reasoning", "tool_input", "tool_output"])
    );
}

#[test]
fn every_op_round_trips() {
    let v: Value = serde_json::from_str(&fixture("ops.json")).unwrap();
    let ops: Vec<Op> = round_trip(&v, "ops.json");
    let kinds: BTreeSet<String> = ops.iter().map(tag).collect();
    assert_eq!(
        kinds,
        set(&[
            "start_turn",
            "steer",
            "interrupt",
            "approve",
            "set_mode",
            "set_model",
            "compact",
            "clear",
            "rewind",
            "rewind_before",
            "provide_input",
            "set_title",
            "kill_task",
        ])
    );
}

#[test]
fn every_user_content_kind_round_trips() {
    let v: Value = serde_json::from_str(&fixture("user-content.json")).unwrap();
    let parts: Vec<UserContent> = round_trip(&v, "user-content.json");
    let kinds: BTreeSet<String> = parts.iter().map(tag).collect();
    assert_eq!(kinds, set(&["text", "mention", "image"]));
    let sources: BTreeSet<String> = v
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["source"]["type"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(sources, set(&["path", "base64", "url"]));
}

#[test]
fn sandbox_policies_round_trip_and_default_to_off() {
    let v: Value = serde_json::from_str(&fixture("sandbox-policies.json")).unwrap();
    let policies: Vec<SandboxPolicy> = round_trip(&v, "sandbox-policies.json");
    let modes: std::collections::HashSet<SandboxMode> = policies.iter().map(|p| p.mode).collect();
    assert_eq!(modes.len(), 3, "every mode appears");
    assert!(matches!(
        policies[2].network,
        NetworkAccess::Proxy { ref allow_domains } if allow_domains.len() == 2
    ));
    // An empty object is the default policy: no sandbox, no network, no temp.
    let empty: SandboxPolicy = serde_json::from_str(r#"{"mode": "off"}"#).unwrap();
    assert_eq!(empty, SandboxPolicy::default());
}

#[test]
fn hook_event_names_are_pascal_case() {
    let names: Vec<String> = HookEventName::ALL
        .iter()
        .map(|e| {
            serde_json::to_value(e)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        names,
        [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "Notification",
            "Stop",
            "SubagentStop",
            "PreCompact",
            "SessionEnd",
        ]
    );
}

#[test]
fn every_approval_decision_round_trips() {
    let v: Value = serde_json::from_str(&fixture("approval-decisions.json")).unwrap();
    let decisions: Vec<ApprovalDecision> = round_trip(&v, "approval-decisions.json");
    let kinds: BTreeSet<String> = decisions.iter().map(tag).collect();
    assert_eq!(
        kinds,
        set(&[
            "allow_once",
            "allow_session",
            "allow_always",
            "edit_then_allow",
            "deny",
        ])
    );
}

#[test]
fn every_permission_target_round_trips() {
    let v: Value = serde_json::from_str(&fixture("targets.json")).unwrap();
    let targets: Vec<PermissionTarget> = round_trip(&v, "targets.json");
    let kinds: BTreeSet<String> = targets.iter().map(tag).collect();
    assert_eq!(kinds, set(&["none", "paths", "command", "url"]));
}

#[test]
fn ids_keep_their_prefix() {
    let v: Value = serde_json::from_str(&fixture("thread.json")).unwrap();
    let mut wrong = v.clone();
    wrong["id"] = Value::String("turn_01kd7jw402e008000000000003".to_owned());
    assert!(serde_json::from_value::<Thread>(wrong).is_err());
}

#[test]
fn tool_output_images_round_trip_and_are_left_out_when_empty() {
    let v: Value = serde_json::from_str(&fixture("tool-output-images.json")).unwrap();
    let kind: ItemKind = round_trip(&v, "tool-output-images.json");
    let ItemKind::ToolResult(result) = kind else {
        panic!("not a tool result")
    };
    assert_eq!(result.output.images.len(), 1);
    assert_eq!(result.output.images[0].label, "page 2");
    // Older transcripts without the field still read; an empty list is not written.
    let mut old = v.clone();
    old["output"].as_object_mut().unwrap().remove("images");
    let kind: ItemKind = serde_json::from_value(old).unwrap();
    let back = serde_json::to_value(&kind).unwrap();
    assert!(back["output"].get("images").is_none(), "{back}");
}
