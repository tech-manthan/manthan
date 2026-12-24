//! `todo`: the session's plan list. Each call replaces the whole list.

use std::fmt::Write as _;
use std::sync::PoisonError;

use async_trait::async_trait;
use manthan_agent_protocol::{TodoItem, TodoStatus};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::output::{model_error, ok};
use crate::{PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input};

const DESCRIPTION: &str = "Keep a plan for a multi-step task. Send the whole list every time \
(it replaces the previous one). Mark one item `in_progress` while you work on it and `completed` \
as soon as it is done. Use it for tasks with three or more steps; skip it for simple requests.";

/// Status of one plan item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatusInput {
    /// Not started.
    Pending,
    /// Being worked on (at most one).
    InProgress,
    /// Done.
    Completed,
}

/// One plan item.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TodoItemInput {
    /// What to do.
    pub content: String,
    /// `pending`, `in_progress` or `completed`.
    pub status: TodoStatusInput,
}

/// Input of `todo`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TodoInput {
    /// The complete plan, in order.
    pub todos: Vec<TodoItemInput>,
}

/// The `todo` tool.
#[derive(Debug, Default)]
pub struct TodoTool;

/// The list as the model sees it.
pub fn render(todos: &[TodoItem]) -> String {
    if todos.is_empty() {
        return "Plan cleared.".to_owned();
    }
    let mut out = String::from("Plan:\n");
    for item in todos {
        let mark = match item.status {
            TodoStatus::Pending => "[ ]",
            TodoStatus::InProgress => "[>]",
            TodoStatus::Completed => "[x]",
        };
        let _ = writeln!(out, "{mark} {}", item.content);
    }
    out
}

#[async_trait]
impl Tool for TodoTool {
    fn name(&self) -> &'static str {
        "todo"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        input::schema::<TodoInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Internal
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let _: TodoInput = input::parse("todo", input)?;
        Ok(PermissionTarget::None)
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let input: TodoInput = input::parse("todo", &input)?;
        if input.todos.iter().any(|t| t.content.trim().is_empty()) {
            return Ok(model_error("Every todo needs non-empty content."));
        }
        let in_progress = input
            .todos
            .iter()
            .filter(|t| t.status == TodoStatusInput::InProgress)
            .count();
        if in_progress > 1 {
            return Ok(model_error(format!(
                "{in_progress} items are in_progress; mark only the one you are working on now."
            )));
        }
        let todos: Vec<TodoItem> = input
            .todos
            .into_iter()
            .map(|t| TodoItem {
                content: t.content.trim().to_owned(),
                status: match t.status {
                    TodoStatusInput::Pending => TodoStatus::Pending,
                    TodoStatusInput::InProgress => TodoStatus::InProgress,
                    TodoStatusInput::Completed => TodoStatus::Completed,
                },
            })
            .collect();
        let text = render(&todos);
        *ctx.todos.lock().unwrap_or_else(PoisonError::into_inner) = todos;
        Ok(ok(text))
    }
}
