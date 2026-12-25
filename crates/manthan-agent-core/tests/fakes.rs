//! The contract fakes of every agent crate plug into `AgentDeps`, and the scripted thread
//! delivers events to subscribers. New agent crates start from this wiring.

use std::collections::BTreeMap;
use std::sync::Arc;

use futures::StreamExt;
use manthan_agent_core::testing::{ScriptedAgent, ScriptedThread};
use manthan_agent_core::{Agent, AgentConfig, AgentDeps, ThreadOptions};
use manthan_agent_protocol::{
    ApprovalDecision, Event, EventEnvelope, ModelRef, Op, PermissionMode, ThreadId, ToolKind,
    UnixMillis, UserContent, UserInput,
};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_protocol::time::FakeClock;
use manthan_providers::ModelProvider;
use manthan_providers::testing::ScriptedProvider;
use manthan_store::testing::{MemoryStore, StaticMemoryLoader};
use manthan_store::{ManthanHome, NewSession, ProjectKey};
use manthan_tools::Tool;
use manthan_tools::testing::FakeTool;

fn model() -> ModelRef {
    ModelRef {
        provider: "fake".to_owned(),
        model: "fake-model".to_owned(),
    }
}

#[tokio::test]
async fn fakes_wire_into_agent_deps() {
    let store = Arc::new(MemoryStore::new());
    let provider: Arc<dyn ModelProvider> = Arc::new(ScriptedProvider::new("fake", []));
    let tool: Arc<dyn Tool> = Arc::new(FakeTool::new("read", ToolKind::Read, "contents"));
    let deps = AgentDeps {
        providers: BTreeMap::from([("fake".to_owned(), provider)]),
        tools: vec![tool],
        permissions: Arc::new(StaticPermissionEngine::allow_all()),
        approvals: Arc::new(ScriptedApprovalUi::new([ApprovalDecision::AllowOnce])),
        sessions: store.clone(),
        transcripts: store.clone(),
        memory: Arc::new(StaticMemoryLoader::default()),
        clock: Arc::new(FakeClock::new(UnixMillis(0))),
        home: ManthanHome::new("/home/test/.manthan"),
        config: Arc::new(AgentConfig::default()),
    };
    assert!(deps.tools[0].is_read_only());
    let id = ThreadId::new_v7();
    deps.sessions
        .create(NewSession {
            id,
            project: ProjectKey("demo-0000".to_owned()),
            project_root: "/work/demo".into(),
            cwd: "/work/demo".into(),
            model: model(),
            mode: PermissionMode::Default,
            created_at: UnixMillis(0),
        })
        .await
        .unwrap();
    assert!(deps.sessions.get(id).await.unwrap().is_some());
}

#[tokio::test]
async fn scripted_thread_delivers_events() {
    let id = ThreadId::new_v7();
    let event = EventEnvelope {
        thread_id: id,
        seq: 0,
        at: UnixMillis(0),
        event: Event::Warning {
            message: "hello".to_owned(),
        },
    };
    let agent = ScriptedAgent::new(Arc::new(ScriptedThread::new(id, [vec![event.clone()]])));
    let thread = agent
        .start_thread(ThreadOptions {
            cwd: "/work/demo".into(),
            project_root: "/work/demo".into(),
            model: model(),
            mode: PermissionMode::Default,
        })
        .await
        .unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: UserInput {
                content: vec![UserContent::Text {
                    text: "hi".to_owned(),
                }],
            },
        })
        .await
        .unwrap();
    assert_eq!(events.next().await, Some(event));
}
