//! The wire format: envelopes, method payloads, framing.

use manthan_agent_protocol::{Op, UserContent, UserInput};
use manthan_app_server::jsonrpc::{ErrorCode, Message, RequestId};
use manthan_app_server::methods::{InitializeParams, ThreadOpParams, ThreadStartParams, names};
use manthan_app_server::testing::pair;
use manthan_app_server::transport::{read_line_message, write_line_message};
use manthan_app_server::{Connection, PROTOCOL_VERSION};
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn envelopes_parse_by_shape() {
    let req: Message = serde_json::from_value(
        json!({"jsonrpc": "2.0", "id": 1, "method": "thread/start", "params": {"cwd": "/work/demo"}}),
    )
    .unwrap();
    assert!(matches!(
        req,
        Message::Request {
            id: RequestId::Number(1),
            ..
        }
    ));
    let note: Message =
        serde_json::from_value(json!({"jsonrpc": "2.0", "method": "initialized"})).unwrap();
    assert!(matches!(note, Message::Notification { .. }));
    let ok: Message =
        serde_json::from_value(json!({"jsonrpc": "2.0", "id": "a", "result": {}})).unwrap();
    assert!(matches!(ok, Message::Response { .. }));
    let err: Message = serde_json::from_value(
        json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "bad"}}),
    )
    .unwrap();
    assert!(matches!(err, Message::Error { id: None, .. }));
    assert!(serde_json::from_value::<Message>(json!({"jsonrpc": "1.0", "method": "x"})).is_err());
    assert_eq!(ErrorCode::ThreadNotFound.code(), -32003);
}

#[test]
fn params_use_protocol_types_unchanged() {
    let init: InitializeParams = serde_json::from_value(json!({
        "client_info": {"name": "test-client", "version": "0.1"},
        "protocol_version": PROTOCOL_VERSION,
        "capabilities": {"approvals": true, "opt_out_events": ["item_delta"]}
    }))
    .unwrap();
    assert!(init.capabilities.approvals);
    let start: ThreadStartParams =
        serde_json::from_value(json!({"cwd": "/work/demo", "mode": "plan"})).unwrap();
    assert_eq!(start.options.cwd, std::path::PathBuf::from("/work/demo"));
    let op = ThreadOpParams {
        thread_id: "thr_01kd7jw400e008000000000001".parse().unwrap(),
        op: Op::StartTurn {
            input: UserInput {
                content: vec![UserContent::Text {
                    text: "hi".to_owned(),
                }],
            },
        },
    };
    let v = serde_json::to_value(&op).unwrap();
    assert_eq!(v["op"]["type"], "start_turn");
    assert_eq!(names::THREAD_OP, "thread/op");
}

#[tokio::test]
async fn line_framing_round_trips_and_skips_blank_lines() {
    let mut out = Vec::new();
    let msg = Message::notification(names::INITIALIZED, json!({}));
    write_line_message(&mut out, &msg).await.unwrap();
    out.extend_from_slice(b"\n\n");
    write_line_message(&mut out, &msg).await.unwrap();
    let mut reader = tokio::io::BufReader::new(&out[..]);
    let mut buf = Vec::new();
    assert_eq!(
        read_line_message(&mut reader, &mut buf).await.unwrap(),
        Some(msg.clone())
    );
    assert_eq!(
        read_line_message(&mut reader, &mut buf).await.unwrap(),
        Some(msg)
    );
    assert_eq!(
        read_line_message(&mut reader, &mut buf).await.unwrap(),
        None
    );
    let mut bad = tokio::io::BufReader::new(&b"{not json}\n"[..]);
    assert!(read_line_message(&mut bad, &mut buf).await.is_err());
}

#[tokio::test]
async fn memory_pair_delivers_both_ways() {
    let (mut a, mut b) = pair();
    let msg = Message::request(RequestId::Number(7), names::SHUTDOWN, json!({}));
    a.send(&msg).await.unwrap();
    assert_eq!(b.recv().await.unwrap(), msg);
    drop(a);
    assert!(b.recv().await.is_err());
}

/// The WebSocket client used by transport tests is available.
#[test]
fn websocket_client_is_linked() {
    let _ = tokio_tungstenite::tungstenite::Message::text("x");
}
