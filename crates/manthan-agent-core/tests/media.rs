//! Media input through whole turns: pasted images and `@` mentions of media files, `read`
//! of a picture, image blocks for a vision model, descriptions from the vision fallback
//! model, and notes for a text-only model.

#![allow(clippy::assert_is_empty)] // readable checks of requests

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use common::*;
use manthan_agent_core::config::AgentConfig;
use manthan_agent_core::{Agent, CoreAgent, ThreadOptions};
use manthan_agent_protocol::{ImageSource, Op, PermissionMode, UserContent, UserInput};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_providers::testing::ScriptedProvider;
use manthan_providers::{ChatRequest, ContentBlock};
use manthan_tools::Tool;
use serde_json::json;

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../manthan-media/tests/samples")
}

fn media_config() -> AgentConfig {
    let mut c = test_config();
    c.media.enabled = true;
    c
}

fn vision(provider: ScriptedProvider, on: bool) -> ScriptedProvider {
    let mut caps = ScriptedProvider::default_capabilities();
    caps.vision = on;
    provider.with_capabilities(caps)
}

fn pasted() -> UserInput {
    let png = std::fs::read(samples().join("picture.png")).unwrap();
    UserInput {
        content: vec![
            UserContent::Text {
                text: "what is in this picture?".into(),
            },
            UserContent::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: base64::engine::general_purpose::STANDARD.encode(png),
                },
            },
        ],
    }
}

fn opts(dir: &Path) -> ThreadOptions {
    ThreadOptions {
        cwd: dir.to_owned(),
        project_root: dir.to_owned(),
        model: model(),
        mode: PermissionMode::Default,
    }
}

async fn run(
    provider: Arc<ScriptedProvider>,
    tools: Vec<Arc<dyn Tool>>,
    config: AgentConfig,
    dir: &Path,
    input: UserInput,
) {
    let (deps, _) = deps(
        provider,
        tools,
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        config,
    );
    let agent = CoreAgent::new(deps);
    let thread = agent.start_thread(opts(dir)).await.unwrap();
    let mut events = thread.subscribe();
    thread.submit(Op::StartTurn { input }).await.unwrap();
    until_done(&mut events).await;
}

fn images(request: &ChatRequest) -> Vec<&ContentBlock> {
    request
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter(|b| matches!(b, ContentBlock::Image { .. }))
        .collect()
}

#[tokio::test]
async fn a_pasted_image_reaches_a_vision_model_as_an_image_block() {
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(vision(
        ScriptedProvider::new("fake", [text("A pattern.")]),
        true,
    ));
    run(
        provider.clone(),
        vec![],
        media_config(),
        dir.path(),
        pasted(),
    )
    .await;
    let request = &provider.requests()[0];
    let blocks = images(request);
    assert_eq!(blocks.len(), 1);
    let ContentBlock::Image { media_type, .. } = blocks[0] else {
        unreachable!()
    };
    assert_eq!(media_type, "image/png");
    assert!(
        seen(request).contains("Image pasted.png (320×240)"),
        "{}",
        seen(request)
    );
}

#[tokio::test]
async fn a_text_only_model_gets_a_note_or_the_fallback_description() {
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(vision(
        ScriptedProvider::new("fake", [text("Cannot see.")]),
        false,
    ));
    run(
        provider.clone(),
        vec![],
        media_config(),
        dir.path(),
        pasted(),
    )
    .await;
    let request = &provider.requests()[0];
    assert!(images(request).is_empty());
    assert!(
        seen(request).contains("this model cannot see images"),
        "{}",
        seen(request)
    );

    // With a vision model configured, its description goes in instead.
    let mut config = media_config();
    config.media.vision_fallback = true;
    config.media.vision_model = Some("fake/looker".into());
    let provider = Arc::new(vision(
        ScriptedProvider::new("fake", [text("Blue and grey stripes."), text("Stripes.")]),
        false,
    ));
    run(provider.clone(), vec![], config, dir.path(), pasted()).await;
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].model, "looker");
    assert_eq!(images(&requests[0]).len(), 1);
    assert!(images(&requests[1]).is_empty());
    assert!(
        seen(&requests[1]).contains("(described by another model): Blue and grey stripes."),
        "{}",
        seen(&requests[1])
    );
}

#[tokio::test]
async fn media_off_leaves_pasted_images_out() {
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(vision(ScriptedProvider::new("fake", [text("ok")]), true));
    run(
        provider.clone(),
        vec![],
        test_config(),
        dir.path(),
        pasted(),
    )
    .await;
    assert!(images(&provider.requests()[0]).is_empty());
}

#[tokio::test]
async fn a_mentioned_document_is_converted_into_the_message() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        samples().join("report.docx"),
        dir.path().join("report.docx"),
    )
    .unwrap();
    let provider = Arc::new(ScriptedProvider::new("fake", [text("ok")]));
    let input = UserInput {
        content: vec![
            UserContent::Text {
                text: "summarise".into(),
            },
            UserContent::Mention {
                path: "report.docx".into(),
            },
        ],
    };
    run(
        provider.clone(),
        vec![],
        media_config(),
        dir.path(),
        input.clone(),
    )
    .await;
    let shown = seen(&provider.requests()[0]);
    assert!(shown.contains("# Quarterly Garden Report"), "{shown}");

    // Off: the binary file is not attached.
    let provider = Arc::new(ScriptedProvider::new("fake", [text("ok")]));
    run(provider.clone(), vec![], test_config(), dir.path(), input).await;
    let shown = seen(&provider.requests()[0]);
    assert!(shown.contains("not a text file"), "{shown}");
}

#[tokio::test]
async fn read_of_a_picture_attaches_it_after_the_tool_result() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(samples().join("picture.jpg"), dir.path().join("photo.jpg")).unwrap();
    let provider = Arc::new(vision(
        ScriptedProvider::new(
            "fake",
            [
                calls(&[("call_1", "read", json!({"path": "photo.jpg"}))]),
                text("A photo."),
            ],
        ),
        true,
    ));
    let files = Arc::new(manthan_tools::state::FileState::default());
    let read: Arc<dyn Tool> = Arc::new(manthan_tools::read::ReadTool::new(files));
    run(
        provider.clone(),
        vec![read],
        media_config(),
        dir.path(),
        input("look"),
    )
    .await;
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    let last = requests[1].messages.last().unwrap();
    assert!(last.content.len() > 1, "{}", seen(&requests[1]));
    assert!(matches!(last.content[0], ContentBlock::ToolResult { .. }));
    assert!(
        matches!(last.content[1], ContentBlock::Image { .. }),
        "{:?}",
        last.content
    );
    assert!(
        seen(&requests[1]).contains("Image photo.jpg (320×240)"),
        "{}",
        seen(&requests[1])
    );
}
