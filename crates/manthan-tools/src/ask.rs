//! `ask_user`: one question to the person at the keyboard, with optional choices.
//!
//! The tool does not talk to a terminal itself: the agent core gives each call a
//! [`QuestionHook`] (`ToolContext::questions`) that shows the question to every client as an
//! `input_requested` event and waits for the `provide_input` answer. Without a hook (a headless
//! run nobody answers) the model is told that no one can answer.

use async_trait::async_trait;
use manthan_agent_protocol::{InputResponse, ToolCallId};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::output::{model_error, ok};
use crate::{PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input};

const DESCRIPTION: &str = "Ask the user one short question when you cannot go on without their \
decision (which of two designs, a missing value, permission for a risky step). Give `options` \
when the answer is one of a few choices. Do not use it for things you can find out yourself by \
reading the code or running a command.";

/// Most choices one question may offer.
pub const MAX_OPTIONS: usize = 8;
/// Longest question, in characters.
pub const MAX_QUESTION_CHARS: usize = 2_000;

/// A question as the hook receives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The call asking.
    pub call_id: ToolCallId,
    /// The question text.
    pub message: String,
    /// Choices (empty: free text).
    pub options: Vec<String>,
}

/// Shows a question to the user and waits for the answer.
#[async_trait]
pub trait QuestionHook: Send + Sync {
    /// Asks; returns the answer, or `Cancel` when `cancel` fires first.
    async fn ask(&self, question: Question, cancel: &CancellationToken) -> InputResponse;
}

/// Input of `ask_user`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskUserInput {
    /// The question, in one or two sentences.
    pub question: String,
    /// Up to eight short choices; leave out for a free-text answer.
    #[serde(default)]
    pub options: Vec<String>,
}

/// The `ask_user` tool.
#[derive(Debug, Default)]
pub struct AskUserTool;

/// Checks the input; `Err` is a message for the model.
fn validate(input: &AskUserInput) -> Result<(String, Vec<String>), String> {
    let question = input.question.trim();
    if question.is_empty() {
        return Err("The question is empty.".to_owned());
    }
    if question.chars().count() > MAX_QUESTION_CHARS {
        return Err(format!(
            "The question is longer than {MAX_QUESTION_CHARS} characters; ask something shorter."
        ));
    }
    let options: Vec<String> = input
        .options
        .iter()
        .map(|o| o.trim().to_owned())
        .filter(|o| !o.is_empty())
        .collect();
    if options.len() > MAX_OPTIONS {
        return Err(format!("Give at most {MAX_OPTIONS} options."));
    }
    let mut seen = std::collections::HashSet::new();
    if options.iter().any(|o| !seen.insert(o.to_lowercase())) {
        return Err("The options repeat; give each choice once.".to_owned());
    }
    Ok((question.to_owned(), options))
}

/// The answer as the model reads it.
pub fn render(response: &InputResponse) -> ToolOutput {
    match response {
        InputResponse::Accept { content } => {
            let text = match content {
                Value::String(s) => s.clone(),
                Value::Object(map) => map
                    .get("answer")
                    .and_then(Value::as_str)
                    .map_or_else(|| content.to_string(), str::to_owned),
                other => other.to_string(),
            };
            if text.trim().is_empty() {
                ok("The user answered with an empty reply.")
            } else {
                ok(format!("The user answered: {}", text.trim()))
            }
        }
        InputResponse::Decline => ok(
            "The user declined to answer. Go on with your best judgement, or stop and explain what you need.",
        ),
        InputResponse::Cancel => {
            model_error("The question was withdrawn before the user answered.")
        }
    }
}

#[async_trait]
impl Tool for AskUserTool {
    fn name(&self) -> &'static str {
        "ask_user"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        input::schema::<AskUserInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Internal
    }

    fn permission_target(
        &self,
        input: &Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let _: AskUserInput = input::parse("ask_user", input)?;
        Ok(PermissionTarget::None)
    }

    async fn run(&self, input: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let input: AskUserInput = input::parse("ask_user", &input)?;
        let (message, options) = match validate(&input) {
            Ok(v) => v,
            Err(e) => return Ok(model_error(e)),
        };
        let Some(hook) = ctx.questions.clone() else {
            return Ok(model_error(
                "Nobody can answer questions in this session; decide yourself and say what you assumed.",
            ));
        };
        let question = Question {
            call_id: ctx.call_id.clone(),
            message,
            options,
        };
        let response = hook.ask(question, &ctx.cancel).await;
        if ctx.cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        Ok(render(&response))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inp(q: &str, options: &[&str]) -> AskUserInput {
        AskUserInput {
            question: q.into(),
            options: options.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn validation() {
        assert_eq!(
            validate(&inp(" Which? ", &[" a ", "", "b"])).unwrap(),
            ("Which?".to_owned(), vec!["a".to_owned(), "b".to_owned()])
        );
        assert!(validate(&inp("  ", &[])).is_err());
        assert!(validate(&inp(&"x".repeat(MAX_QUESTION_CHARS + 1), &[])).is_err());
        assert!(validate(&inp("q", &["1", "2", "3", "4", "5", "6", "7", "8", "9"])).is_err());
        assert!(
            validate(&inp("q", &["Yes", "yes"]))
                .unwrap_err()
                .contains("repeat")
        );
    }

    #[test]
    fn answers_render_for_the_model() {
        let text = |r| render(&r).content;
        assert_eq!(
            text(InputResponse::Accept {
                content: json!("blue")
            }),
            "The user answered: blue"
        );
        assert_eq!(
            text(InputResponse::Accept {
                content: json!({"answer": "red"})
            }),
            "The user answered: red"
        );
        assert_eq!(
            text(InputResponse::Accept {
                content: json!({"n": 1})
            }),
            "The user answered: {\"n\":1}"
        );
        assert!(
            text(InputResponse::Accept {
                content: json!(" ")
            })
            .contains("empty")
        );
        assert!(text(InputResponse::Decline).contains("declined"));
        assert!(render(&InputResponse::Cancel).is_error);
    }
}
