//! The server against fakes: questions to the user (`input/request`), which the core does not
//! ask yet; `$/cancelRequest` of a slow `thread/list`; storage failures; a thread that never
//! starts.

#![allow(clippy::too_many_lines)]

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_agent_core::{Agent, ThreadHandle, ThreadOptions};
use manthan_agent_protocol::{
    AgentError, AgentErrorCode, Event, EventEnvelope, ForkPoint, InputRequest, InputRequestId,
    InputResponse, InputSource, ItemId, ModelRef, Op, PermissionMode, Thread, ThreadId, ToolCallId,
    TurnId, TurnStatus, UnixMillis, Usage,
};
use manthan_app_server::jsonrpc::{ErrorCode, Message};
use manthan_app_server::methods::{PeerInfo, names};
use manthan_app_server::testing::pair;
use manthan_app_server::{AppServer, AppServerDeps, Limits, ThreadDefaults};
use manthan_protocol::time::SystemClock;
use manthan_store::testing::MemoryStore;
use manthan_store::{
    ProjectKey, SearchHit, SessionFilter, SessionMeta, SessionPatch, SessionStore, StoreError,
    TranscriptEntry, TranscriptStore,
};
use serde_json::json;
use support::{Client, envelopes, server_requests};

/// A thread that asks one question per turn and ends the turn when it is answered.
struct AskingThread {
    id: ThreadId,
    sender: tokio::sync::broadcast::Sender<EventEnvelope>,
    seq: Mutex<u64>,
    started: Mutex<bool>,
    turn: Mutex<Option<(TurnId, InputRequestId)>>,
    answers: Mutex<Vec<(InputRequestId, InputResponse)>>,
    /// Emits nothing at all on subscribe (a broken agent).
    silent: bool,
}

impl AskingThread {
    fn new(silent: bool) -> Self {
        Self {
            id: ThreadId::new_v7(),
            sender: tokio::sync::broadcast::Sender::new(256),
            seq: Mutex::new(0),
            started: Mutex::new(false),
            turn: Mutex::new(None),
            answers: Mutex::new(Vec::new()),
            silent,
        }
    }

    fn emit(&self, event: Event) {
        let mut seq = self.seq.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self.sender.send(EventEnvelope {
            thread_id: self.id,
            seq: *seq,
            at: UnixMillis(5),
            event,
        });
        *seq += 1;
    }

    fn thread(&self) -> Thread {
        Thread {
            id: self.id,
            created_at: UnixMillis(1),
            updated_at: UnixMillis(1),
            project_root: "/p".into(),
            cwd: "/p".into(),
            title: None,
            model: ModelRef {
                provider: "fake".into(),
                model: "m".into(),
            },
            mode: PermissionMode::Default,
            forked_from: None,
        }
    }

    fn end(&self, status: TurnStatus) {
        let open = self
            .turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((turn_id, request_id)) = open {
            self.emit(Event::InputResolved { request_id });
            self.emit(Event::TurnCompleted {
                turn_id,
                status,
                usage: Usage::default(),
                error: None,
            });
        }
    }
}

#[async_trait]
impl ThreadHandle for AskingThread {
    fn id(&self) -> ThreadId {
        self.id
    }

    async fn submit(&self, op: Op) -> Result<(), AgentError> {
        match op {
            Op::StartTurn { .. } => {
                let turn_id = TurnId::new_v7();
                let request_id = InputRequestId::new_v7();
                *self.turn.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some((turn_id, request_id));
                self.emit(Event::TurnStarted {
                    turn_id,
                    model: self.thread().model,
                });
                self.emit(Event::InputRequested {
                    request: InputRequest {
                        id: request_id,
                        turn_id,
                        source: InputSource::AskUser {
                            call_id: ToolCallId("c1".into()),
                        },
                        message: "Which file?".into(),
                        options: vec!["a.rs".into(), "b.rs".into()],
                        schema: None,
                    },
                });
                Ok(())
            }
            Op::ProvideInput {
                request_id,
                response,
            } => {
                let waiting = self
                    .turn
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_some_and(|(_, r)| r == request_id);
                if !waiting {
                    return Err(AgentError {
                        code: AgentErrorCode::Internal,
                        message: "no such question".into(),
                    });
                }
                self.answers
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((request_id, response));
                self.end(TurnStatus::Completed);
                Ok(())
            }
            Op::Interrupt => {
                self.end(TurnStatus::Interrupted);
                Ok(())
            }
            _ => Err(AgentError {
                code: AgentErrorCode::Internal,
                message: "unsupported operation".into(),
            }),
        }
    }

    fn subscribe(&self) -> BoxStream<'static, EventEnvelope> {
        let rx = self.sender.subscribe();
        let first = !std::mem::replace(
            &mut *self.started.lock().unwrap_or_else(PoisonError::into_inner),
            true,
        );
        if first && !self.silent {
            self.emit(Event::ThreadStarted {
                thread: self.thread(),
            });
        }
        Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.ok().map(|e| (e, rx))
        }))
    }

    async fn shutdown(&self) -> Result<(), AgentError> {
        Ok(())
    }
}

struct FakeAgent {
    threads: Mutex<Vec<Arc<AskingThread>>>,
    silent: bool,
}

#[async_trait]
impl Agent for FakeAgent {
    async fn start_thread(
        &self,
        _options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        let thread = Arc::new(AskingThread::new(self.silent));
        self.threads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(thread.clone());
        Ok(thread)
    }

    async fn resume_thread(
        &self,
        _id: ThreadId,
        _options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        Err(AgentError {
            code: AgentErrorCode::Storage,
            message: "no".into(),
        })
    }

    async fn fork_thread(
        &self,
        _fork: ForkPoint,
        _options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        Err(AgentError {
            code: AgentErrorCode::Storage,
            message: "no".into(),
        })
    }
}

/// A session store whose `list` never ends and whose `get` and `search` fail.
struct StuckSessions;

#[async_trait]
impl SessionStore for StuckSessions {
    async fn create(&self, _new: manthan_store::NewSession) -> Result<SessionMeta, StoreError> {
        Err(StoreError::Database("x".into()))
    }
    async fn get(&self, _id: ThreadId) -> Result<Option<SessionMeta>, StoreError> {
        Err(StoreError::Database("the index is broken".into()))
    }
    async fn list(&self, _filter: SessionFilter) -> Result<Vec<SessionMeta>, StoreError> {
        std::future::pending().await
    }
    async fn update(&self, _id: ThreadId, _patch: SessionPatch) -> Result<SessionMeta, StoreError> {
        Err(StoreError::Database("x".into()))
    }
    async fn fork(
        &self,
        _fork: ForkPoint,
        _new_id: ThreadId,
        _at: UnixMillis,
    ) -> Result<SessionMeta, StoreError> {
        Err(StoreError::Database("x".into()))
    }
    async fn search(
        &self,
        _query: &str,
        _filter: SessionFilter,
    ) -> Result<Vec<SearchHit>, StoreError> {
        Err(StoreError::Database("the index is broken".into()))
    }
    async fn index(
        &self,
        _id: ThreadId,
        _items: &[manthan_agent_protocol::Item],
    ) -> Result<(), StoreError> {
        Ok(())
    }
}

struct NoTranscripts;

#[async_trait]
impl TranscriptStore for NoTranscripts {
    async fn append(
        &self,
        _thread: ThreadId,
        _entries: &[TranscriptEntry],
    ) -> Result<(), StoreError> {
        Ok(())
    }
    async fn load(&self, _thread: ThreadId) -> Result<Vec<TranscriptEntry>, StoreError> {
        Ok(Vec::new())
    }
}

fn server(agent: Arc<FakeAgent>, sessions: Arc<dyn SessionStore>) -> AppServer {
    let limits = Limits {
        open_timeout: Duration::from_millis(200),
        ..Limits::default()
    };
    AppServer::new(AppServerDeps {
        agent,
        sessions,
        transcripts: Arc::new(NoTranscripts),
        clock: Arc::new(SystemClock),
        defaults: ThreadDefaults {
            model: Some(ModelRef {
                provider: "fake".into(),
                model: "m".into(),
            }),
            mode: PermissionMode::Default,
        },
        home: PathBuf::from("/h"),
        server_info: PeerInfo {
            name: "manthan".into(),
            version: "t".into(),
        },
        limits,
    })
}

fn connect(server: &AppServer) -> Client {
    let (a, b) = pair();
    let s = server.clone();
    Client::new(b, tokio::spawn(async move { s.serve_connection(a).await }))
}

fn agent(silent: bool) -> Arc<FakeAgent> {
    Arc::new(FakeAgent {
        threads: Mutex::new(Vec::new()),
        silent,
    })
}

fn cwd() -> PathBuf {
    std::env::temp_dir()
}

#[tokio::test]
async fn questions_go_to_clients_that_answer_them() {
    let agent = agent(false);
    let server = server(agent.clone(), Arc::new(MemoryStore::new()));
    let mut c = connect(&server);
    c.initialize(json!({"input_requests": true})).await;
    let thread = c.start(&cwd()).await;
    c.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": []}}),
    )
    .await
    .unwrap();
    let before = c
        .until(|m| matches!(m, Message::Request { method, .. } if method == names::INPUT_REQUEST))
        .await;
    let (id, _, params) = server_requests(&before).pop().unwrap();
    assert_eq!(params["request"]["message"], "Which file?");
    assert_eq!(params["request"]["options"], json!(["a.rs", "b.rs"]));
    c.send(Message::response(
        id,
        json!({"response": {"type": "accept", "content": "b.rs"}}),
    ))
    .await;
    let after = c.until_turn_completed().await;
    // Answered through the server request: nothing to withdraw.
    assert!(after.iter().all(
        |m| !matches!(m, Message::Notification { method, .. } if method == names::CANCEL_REQUEST)
    ));
    let answers = agent.threads.lock().unwrap()[0]
        .answers
        .lock()
        .unwrap()
        .clone();
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0].1,
        InputResponse::Accept {
            content: json!("b.rs")
        }
    );
}

#[tokio::test]
async fn an_error_answer_to_a_question_cancels_it_and_an_interrupt_withdraws_it() {
    let agent = agent(false);
    let server = server(agent.clone(), Arc::new(MemoryStore::new()));
    let mut c = connect(&server);
    c.initialize(json!({"input_requests": true, "approvals": true}))
        .await;
    let thread = c.start(&cwd()).await;

    c.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": []}}),
    )
    .await
    .unwrap();
    let before = c.until(|m| matches!(m, Message::Request { .. })).await;
    let (id, _, _) = server_requests(&before).pop().unwrap();
    c.send(Message::error(
        Some(id),
        ErrorCode::InternalError.with("dismissed"),
    ))
    .await;
    c.until_turn_completed().await;
    let answers = agent.threads.lock().unwrap()[0]
        .answers
        .lock()
        .unwrap()
        .clone();
    assert_eq!(answers[0].1, InputResponse::Cancel);

    c.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": []}}),
    )
    .await
    .unwrap();
    let before = c.until(|m| matches!(m, Message::Request { .. })).await;
    let (id, _, _) = server_requests(&before).pop().unwrap();
    c.call(names::TURN_INTERRUPT, json!({"thread_id": thread}))
        .await
        .unwrap();
    let after = c.until_turn_completed().await;
    let withdrawn: Vec<_> = after
        .iter()
        .filter(|m| matches!(m, Message::Notification { method, params: Some(p), .. } if method == names::CANCEL_REQUEST && p["id"] == json!(id)))
        .collect();
    assert_eq!(withdrawn.len(), 1, "{after:?}");
    // The withdrawal comes before the input_resolved event.
    let cancel_at = after.iter().position(|m| matches!(m, Message::Notification { method, .. } if method == names::CANCEL_REQUEST)).unwrap();
    let resolved_at = after
        .iter()
        .position(|m| support::event_type(m) == Some("input_resolved"))
        .unwrap();
    assert!(cancel_at < resolved_at);
    // A late answer goes nowhere.
    c.send(Message::response(
        id,
        json!({"response": {"type": "decline"}}),
    ))
    .await;
    assert_eq!(
        c.call(names::THREAD_CLOSE, json!({"thread_id": thread}))
            .await
            .unwrap(),
        json!({})
    );
    assert_eq!(
        agent.threads.lock().unwrap()[0]
            .answers
            .lock()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn without_the_capability_questions_are_events_only() {
    let agent = agent(false);
    let server = server(agent.clone(), Arc::new(MemoryStore::new()));
    let mut c = connect(&server);
    c.initialize(json!({})).await;
    let thread = c.start(&cwd()).await;
    c.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": []}}),
    )
    .await
    .unwrap();
    let before = c
        .until(|m| support::event_type(m) == Some("input_requested"))
        .await;
    assert_eq!(server_requests(&before).len(), 0);
    let request_id = envelopes(&before)
        .into_iter()
        .find_map(|e| match e.event {
            Event::InputRequested { request } => Some(request.id),
            _ => None,
        })
        .unwrap();
    c.call(
        names::THREAD_OP,
        json!({"thread_id": thread, "op": {"type": "provide_input", "request_id": request_id, "response": {"type": "decline"}}}),
    )
    .await
    .unwrap();
    let after = c.until_turn_completed().await;
    assert_eq!(server_requests(&after).len(), 0);
    assert_eq!(
        agent.threads.lock().unwrap()[0].answers.lock().unwrap()[0].1,
        InputResponse::Decline
    );
}

#[tokio::test]
async fn a_slow_list_can_be_cancelled_and_storage_errors_are_agent_errors() {
    let server = server(agent(false), Arc::new(StuckSessions));
    let mut c = connect(&server);
    c.initialize(json!({})).await;
    let slow = c.request(names::THREAD_LIST, json!({})).await;
    // Other requests are not held up by it.
    let read = c
        .call(names::THREAD_READ, json!({"thread_id": ThreadId::new_v7()}))
        .await
        .unwrap_err();
    assert_eq!(read.code, ErrorCode::AgentError.code());
    assert_eq!(read.data, Some(json!({"agent_code": "storage"})));
    let search = c
        .call(names::THREAD_LIST, json!({"query": "x"}))
        .await
        .unwrap_err();
    assert_eq!(search.data, Some(json!({"agent_code": "storage"})));
    // Cancelling something unknown does nothing.
    c.notify(names::CANCEL_REQUEST, json!({"id": 999})).await;
    c.notify(names::CANCEL_REQUEST, json!({"nonsense": true}))
        .await;
    c.notify(names::CANCEL_REQUEST, json!({"id": slow})).await;
    let e = c.answer(&slow).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::RequestCancelled.code());
    // Only once: a second cancel of the same id sends nothing.
    c.notify(names::CANCEL_REQUEST, json!({"id": slow})).await;
    let e = c
        .call(names::THREAD_READ, json!({"thread_id": ThreadId::new_v7()}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::AgentError.code());
}

#[tokio::test]
async fn a_thread_that_does_not_start_is_an_internal_error() {
    let server = server(agent(true), Arc::new(MemoryStore::new()));
    let mut c = connect(&server);
    c.initialize(json!({})).await;
    let id = c.request(names::THREAD_START, json!({"cwd": cwd()})).await;
    let e = c.answer(&id).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::InternalError.code());
    assert_eq!(server.open_threads().len(), 0);
}

#[tokio::test]
async fn resume_and_fork_failures_of_the_agent_are_agent_errors() {
    let store = Arc::new(MemoryStore::new());
    let id = ThreadId::new_v7();
    store
        .create(manthan_store::NewSession {
            id,
            project: ProjectKey::for_root(std::path::Path::new("/p")),
            project_root: "/p".into(),
            cwd: "/p".into(),
            model: ModelRef {
                provider: "fake".into(),
                model: "m".into(),
            },
            mode: PermissionMode::Default,
            created_at: UnixMillis(1),
        })
        .await
        .unwrap();
    let server = server(agent(false), store);
    let mut c = connect(&server);
    c.initialize(json!({})).await;
    let e = c
        .call(names::THREAD_RESUME, json!({"thread_id": id, "cwd": cwd()}))
        .await
        .unwrap_err();
    assert_eq!(e.data, Some(json!({"agent_code": "storage"})));
    let e = c
        .call(
            names::THREAD_FORK,
            json!({"fork": {"thread_id": id, "through_item": ItemId::new_v7()}, "cwd": cwd()}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.data, Some(json!({"agent_code": "storage"})));
    let listed = c
        .call(names::THREAD_LIST, json!({"limit": 5000}))
        .await
        .unwrap();
    assert_eq!(listed["threads"][0]["id"], json!(id));
}
