//! The Rust use shown in `sdk/agent/README.md`: the core embedded directly (no JSON-RPC), and
//! the app-server served in-process over a memory connection. Keep both in step with it.

mod support;

use futures::StreamExt as _;
use manthan_agent_core::{Agent as _, ThreadOptions};
use manthan_agent_protocol::{Event, Op, PermissionMode, TurnStatus, UserContent, UserInput};
use manthan_app_server::jsonrpc::{Message, RequestId};
use manthan_app_server::testing::pair;
use manthan_app_server::{AppServer, Connection as _};
use serde_json::json;
use support::{Harness, Options, model, text};

#[tokio::test]
async fn embedding_the_core_directly() {
    let h = Harness::new(Options {
        script: vec![text("All tests pass.")],
        ..Options::default()
    });
    let agent = h.agent();

    // As in the README.
    let thread = agent
        .start_thread(ThreadOptions {
            cwd: h.cwd(),
            project_root: h.cwd(),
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
                    text: "Run the tests.".into(),
                }],
            },
        })
        .await
        .unwrap();
    let mut answer = String::new();
    while let Some(envelope) = events.next().await {
        match envelope.event {
            Event::ItemDelta { delta, .. } => {
                if let manthan_agent_protocol::ItemDelta::Text { text } = delta {
                    answer.push_str(&text);
                }
            }
            Event::TurnCompleted { status, .. } => {
                assert_eq!(status, TurnStatus::Completed);
                break;
            }
            _ => {}
        }
    }
    thread.shutdown().await.unwrap();
    assert_eq!(answer, "All tests pass.");
}

#[tokio::test]
async fn serving_the_app_server_in_process() {
    let h = Harness::new(Options::default());
    let server: AppServer = h.server.clone();

    // As in the README.
    let (server_end, mut client_end) = pair();
    let serving = tokio::spawn(async move { server.serve_connection(server_end).await });
    client_end
        .send(&Message::request(
            RequestId::Number(1),
            "initialize",
            json!({"client_info": {"name": "embedded", "version": "1"}, "protocol_version": "1.0"}),
        ))
        .await
        .unwrap();
    let answer = client_end.recv().await.unwrap();
    assert!(matches!(answer, Message::Response { .. }), "{answer:?}");
    drop(client_end);
    serving.await.unwrap();
}
