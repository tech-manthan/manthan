//! Questions to the user: the `ask_user` tool and MCP elicitation share one path.
//!
//! A question is an `input_requested` event; the client answers with `Op::ProvideInput`, and
//! `input_resolved` follows on the answer and when the turn is interrupted (the question is
//! then withdrawn and the asker gets `cancel`).
//!
//! Questions only go out when the client said it shows them
//! ([`crate::CoreAgent::with_input_requests`]): without that nobody would see the question and
//! the turn would wait until interrupted. Then `ask_user` tells the model that nobody can
//! answer, and an MCP server's question is declined at once with a warning. Subagents never ask:
//! their events do not reach the user as questions.

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use manthan_agent_protocol::{
    Event, InputRequest, InputRequestId, InputResponse, InputSource, TurnId,
};
use manthan_tools::ask::{Question, QuestionHook};
use tokio_util::sync::CancellationToken;

use crate::CoreAgent;
use crate::thread::{Inner, Shared};

impl CoreAgent {
    /// The client shows questions to the user and answers them with `Op::ProvideInput`: the
    /// `ask_user` tool (when `[tools] ask_user` is on) and MCP elicitation then wait for the
    /// answer. Without it, `ask_user` tells the model that nobody can answer and an MCP
    /// server's question is declined at once, so a turn never waits on a question nobody sees
    /// (`manthan exec`, a client that does not handle `input_requested`).
    #[must_use]
    pub fn with_input_requests(self) -> Self {
        let mut shared = Shared::clone(&self.shared);
        shared.input_requests = true;
        Self {
            shared: Arc::new(shared),
        }
    }
}

/// Whether this thread may show questions to the user.
pub(crate) fn answerable(inner: &Inner) -> bool {
    inner.shared.input_requests && inner.parent.is_none()
}

/// A question as the thread sends it.
pub(crate) struct Ask {
    /// The turn asking.
    pub turn_id: TurnId,
    /// Who asks.
    pub source: InputSource,
    /// The question text.
    pub message: String,
    /// Choices (empty: free text).
    pub options: Vec<String>,
    /// JSON Schema of the answer (MCP elicitation).
    pub schema: Option<serde_json::Value>,
}

/// Sends `ask` to the clients and waits for `Op::ProvideInput`, or `cancel`.
///
/// The answer is `cancel` when the turn is interrupted, or when the turn ends and the waiting
/// answer slot is dropped ([`withdraw`]). `input_resolved` follows exactly once, also when
/// this future is dropped.
pub(crate) async fn ask(inner: &Inner, ask: Ask, cancel: &CancellationToken) -> InputResponse {
    let id = InputRequestId::new_v7();
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let mut control = inner.control();
        control.inputs.insert(id, tx);
        control.open_inputs.insert(id);
    }
    let _resolved = Resolve { inner, id };
    inner.events.emit(Event::InputRequested {
        request: InputRequest {
            id,
            turn_id: ask.turn_id,
            source: ask.source,
            message: ask.message,
            options: ask.options,
            schema: ask.schema,
        },
    });
    tokio::select! {
        biased;
        () = cancel.cancelled() => InputResponse::Cancel,
        r = rx => r.unwrap_or(InputResponse::Cancel),
    }
}

/// Emits `input_resolved` for a question still open.
fn resolve(inner: &Inner, id: InputRequestId) {
    let open = {
        let mut control = inner.control();
        control.inputs.remove(&id);
        control.open_inputs.remove(&id)
    };
    if open {
        inner.events.emit(Event::InputResolved { request_id: id });
    }
}

/// Resolves its question when the asker is done with it (answered, cancelled or dropped).
struct Resolve<'a> {
    inner: &'a Inner,
    id: InputRequestId,
}

impl Drop for Resolve<'_> {
    fn drop(&mut self) {
        resolve(self.inner, self.id);
    }
}

/// At the end of a turn: withdraws the questions still open (their askers get `cancel`), so
/// `input_resolved` comes before `turn_completed`.
pub(crate) fn withdraw(inner: &Inner) {
    let open: Vec<InputRequestId> = inner.control().open_inputs.iter().copied().collect();
    for id in open {
        resolve(inner, id);
    }
}

/// The `ask_user` hook of one thread.
pub(crate) struct ThreadQuestions {
    inner: Weak<Inner>,
}

impl ThreadQuestions {
    pub(crate) fn new(inner: Weak<Inner>) -> Self {
        Self { inner }
    }
}

/// The hook for a tool call, when this thread may ask.
pub(crate) fn hook(inner: &Inner) -> Option<Arc<dyn QuestionHook>> {
    (inner.shared.tools_config.ask_user && answerable(inner))
        .then(|| Arc::clone(&inner.questions) as Arc<dyn QuestionHook>)
}

#[async_trait]
impl QuestionHook for ThreadQuestions {
    async fn ask(&self, question: Question, cancel: &CancellationToken) -> InputResponse {
        let Some(inner) = self.inner.upgrade() else {
            return InputResponse::Cancel;
        };
        // Tools run inside a turn; without one there is nothing to tie the question to.
        let Some(turn_id) = inner.control().turn else {
            return InputResponse::Cancel;
        };
        ask(
            &inner,
            Ask {
                turn_id,
                source: InputSource::AskUser {
                    call_id: question.call_id,
                },
                message: question.message,
                options: question.options,
                schema: None,
            },
            cancel,
        )
        .await
    }
}
