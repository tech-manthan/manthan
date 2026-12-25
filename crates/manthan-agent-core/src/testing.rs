//! Fakes: a thread that replays scripted events, so the CLI's TUI can be built and tested without the real engine.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_agent_protocol::{AgentError, AgentErrorCode, EventEnvelope, ForkPoint, Op, ThreadId};

use crate::{Agent, ThreadHandle, ThreadOptions};

/// A thread that answers every `StartTurn` with the next scripted batch of events.
pub struct ScriptedThread {
    id: ThreadId,
    batches: Mutex<std::collections::VecDeque<Vec<EventEnvelope>>>,
    submitted: Mutex<Vec<Op>>,
    sender: tokio::sync::broadcast::Sender<EventEnvelope>,
}

impl ScriptedThread {
    /// A thread with these event batches, one per turn.
    pub fn new(id: ThreadId, batches: impl IntoIterator<Item = Vec<EventEnvelope>>) -> Self {
        Self {
            id,
            batches: Mutex::new(batches.into_iter().collect()),
            submitted: Mutex::default(),
            sender: tokio::sync::broadcast::Sender::new(1024),
        }
    }

    /// Every op submitted, in order.
    pub fn submitted(&self) -> Vec<Op> {
        self.submitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl ThreadHandle for ScriptedThread {
    fn id(&self) -> ThreadId {
        self.id
    }

    async fn submit(&self, op: Op) -> Result<(), AgentError> {
        let starts = matches!(op, Op::StartTurn { .. });
        self.submitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(op);
        if starts {
            let batch = self
                .batches
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front()
                .unwrap_or_default();
            for event in batch {
                // No subscribers is fine.
                let _ = self.sender.send(event);
            }
        }
        Ok(())
    }

    fn subscribe(&self) -> BoxStream<'static, EventEnvelope> {
        let rx = self.sender.subscribe();
        Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(event) => return Some((event, rx)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        }))
    }

    async fn shutdown(&self) -> Result<(), AgentError> {
        Ok(())
    }
}

/// An agent that hands out one prepared thread for every start, resume or fork.
pub struct ScriptedAgent {
    thread: Arc<ScriptedThread>,
}

impl ScriptedAgent {
    /// Hands out `thread`.
    pub fn new(thread: Arc<ScriptedThread>) -> Self {
        Self { thread }
    }
}

#[async_trait]
impl Agent for ScriptedAgent {
    async fn start_thread(
        &self,
        _options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        Ok(self.thread.clone())
    }

    async fn resume_thread(
        &self,
        id: ThreadId,
        _options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        if id == self.thread.id {
            Ok(self.thread.clone())
        } else {
            Err(AgentError {
                code: AgentErrorCode::Storage,
                message: format!("no session {id}"),
            })
        }
    }

    async fn fork_thread(
        &self,
        _fork: ForkPoint,
        _options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        Ok(self.thread.clone())
    }
}
