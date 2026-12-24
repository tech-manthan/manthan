//! Tests for `todo` and the `builtin` set.

mod common;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::{Arc, PoisonError};

use common::{Project, golden, record, run};
use manthan_agent_protocol::{TodoItem, TodoStatus};
use manthan_tools::todo::TodoTool;
use manthan_tools::{PermissionTarget, Tool, ToolError, ToolKind, ToolsConfig, builtin};
use serde_json::json;

#[tokio::test]
async fn todo_replaces_the_plan() {
    let p = Project::new();
    let tool = TodoTool;
    let mut log = String::new();
    for input in [
        json!({"todos": [
            {"content": "Read the code", "status": "completed"},
            {"content": "Fix the bug", "status": "in_progress"},
            {"content": "Run tests", "status": "pending"}
        ]}),
        json!({"todos": [
            {"content": "a", "status": "in_progress"},
            {"content": "b", "status": "in_progress"}
        ]}),
        json!({"todos": [{"content": "  ", "status": "pending"}]}),
        json!({"todos": []}),
    ] {
        let out = run(&tool, &p, input.clone()).await;
        log.push_str(&record(&p, &input, &out));
        log.push_str("\n\n");
        if input["todos"].as_array().unwrap().len() == 3 {
            let todos = p
                .ctx
                .todos
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            assert_eq!(
                todos[1],
                TodoItem {
                    content: "Fix the bug".into(),
                    status: TodoStatus::InProgress
                }
            );
            assert_eq!(todos.len(), 3);
        }
    }
    golden("todo_cases", &log);
    assert!(p.ctx.todos.lock().unwrap().is_empty());
    assert!(matches!(
        tool.run(
            json!({"todos": [{"content": "x", "status": "doing"}]}),
            p.ctx.clone()
        )
        .await,
        Err(ToolError::InvalidInput(_))
    ));
    assert_eq!(
        tool.permission_target(&json!({"todos": []}), &p.ctx)
            .unwrap(),
        PermissionTarget::None
    );
}

#[test]
fn builtin_has_every_tool_with_its_kind() {
    let tools = builtin(Arc::new(ToolsConfig::default()));
    let kinds: Vec<(String, ToolKind, bool)> = tools
        .iter()
        .map(|t| (t.name().to_owned(), t.kind(), t.is_read_only()))
        .collect();
    let want = [
        ("read", ToolKind::Read, true),
        ("write", ToolKind::Edit, false),
        ("edit", ToolKind::Edit, false),
        ("glob", ToolKind::Read, true),
        ("grep", ToolKind::Read, true),
        ("bash", ToolKind::Execute, false),
        ("web_fetch", ToolKind::Network, false),
        ("todo", ToolKind::Internal, false),
    ];
    let want: Vec<(String, ToolKind, bool)> = want
        .iter()
        .map(|(n, k, r)| ((*n).to_owned(), *k, *r))
        .collect();
    assert_eq!(kinds, want);
    let names: HashSet<&str> = tools.iter().map(|t| t.name()).collect();
    assert_eq!(names.len(), tools.len());
}

#[test]
fn every_spec_has_an_object_schema_and_a_description() {
    let mut log = String::new();
    for tool in builtin(Arc::new(ToolsConfig::default())) {
        let spec = tool.spec();
        assert_eq!(spec.input_schema["type"], "object", "{}", spec.name);
        assert!(spec.input_schema.get("$schema").is_none());
        assert!(spec.description.len() > 40, "{}", spec.name);
        let _ = write!(
            log,
            "## {}\n{}\n\n{}\n\n",
            spec.name,
            spec.description,
            serde_json::to_string_pretty(&spec.input_schema).unwrap()
        );
    }
    // The specs are what the model sees: changes show up in review.
    golden("tool_specs", &log);
}

#[test]
fn config_has_the_changed_file_check_on_by_default() {
    let cfg: ToolsConfig = serde_json::from_value(json!({})).unwrap();
    assert!(cfg.check_file_changed);
    let off: ToolsConfig = serde_json::from_value(json!({"check_file_changed": false})).unwrap();
    assert!(!off.check_file_changed);
    assert!(serde_json::from_value::<ToolsConfig>(json!({"nope": 1})).is_err());
}
