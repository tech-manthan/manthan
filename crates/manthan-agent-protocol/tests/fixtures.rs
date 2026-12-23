//! Round-trip tests against the JSON samples in `tests/fixtures/`, written to the shapes in
//! `docs/specs/agent-interfaces.md` § Protocol.
//!
//! Round trip = parse to the typed value, serialize back, compare as JSON values with `null`
//! and absent treated as equal. Every item kind, event kind, op, approval decision and
//! permission target appears at least once (checked below), so a renamed tag fails here.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use manthan_agent_protocol::{
    ApprovalDecision, Event, EventEnvelope, ItemKind, Op, PermissionTarget, Thread, Turn,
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
        ])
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
