//! `read` with a media hook: media files go through it with their pages or seconds, images
//! reach the output, errors reach the model, and without a hook binary files are refused.

#![allow(clippy::assert_is_empty)] // readable checks of outputs

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use manthan_agent_protocol::ImagePart;
use manthan_tools::Tool;
use manthan_tools::media::{MediaFailure, MediaHook, MediaOutput, MediaRange};
use manthan_tools::read::ReadTool;
use manthan_tools::state::FileState;
use manthan_tools::testing::context;
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeMedia {
    calls: Mutex<Vec<(String, MediaRange)>>,
    fail: Option<MediaFailure>,
}

#[async_trait]
impl MediaHook for FakeMedia {
    fn converts(&self, path: &Path, head: &[u8], ranged: bool) -> bool {
        head.starts_with(b"\x89PNG")
            || path.extension().is_some_and(|e| e == "pdf")
            || (ranged && path.extension().is_some_and(|e| e == "csv"))
    }

    async fn convert_file(
        &self,
        path: &Path,
        range: MediaRange,
        _cancel: CancellationToken,
    ) -> Result<MediaOutput, MediaFailure> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        self.calls.lock().unwrap().push((name.clone(), range));
        if let Some(f) = &self.fail {
            return Err(f.clone());
        }
        Ok(MediaOutput {
            text: format!("Converted {name}.\n\n[Image: page 1]"),
            images: vec![ImagePart {
                media_type: "image/png".into(),
                data: "AAAA".into(),
                label: "page 1".into(),
            }],
            omitted: Some("pages 2–9 (read with pages \"2-9\")".into()),
        })
    }

    async fn convert_body(
        &self,
        _body: Vec<u8>,
        _content_type: &str,
        _name: &str,
        _cancel: CancellationToken,
    ) -> Option<Result<MediaOutput, MediaFailure>> {
        None
    }
}

fn setup() -> (tempfile::TempDir, ReadTool) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("p.png"), b"\x89PNG\r\n\x1a\n\0\0binary").unwrap();
    std::fs::write(dir.path().join("doc.pdf"), b"%PDF-1.7\n\0").unwrap();
    std::fs::write(dir.path().join("t.csv"), "a,b\n1,2\n").unwrap();
    (dir, ReadTool::new(Arc::new(FileState::default())))
}

#[tokio::test]
async fn media_files_go_through_the_hook_with_their_range() {
    let (dir, read) = setup();
    let hook = Arc::new(FakeMedia::default());
    let mut ctx = context(dir.path().to_owned());
    ctx.media = Some(hook.clone());
    let out = read
        .run(json!({"path": "doc.pdf", "pages": "3-5"}), ctx.clone())
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.starts_with("doc.pdf:\n\nConverted doc.pdf."),
        "{}",
        out.content
    );
    assert!(
        out.content
            .contains("[Not included: pages 2–9 (read with pages \"2-9\")]"),
        "{}",
        out.content
    );
    assert_eq!(out.images.len(), 1);
    assert_eq!(hook.calls.lock().unwrap()[0].1.pages, Some((3, 5)));

    read.run(
        json!({"path": "p.png", "seconds": "1:00-1:30"}),
        ctx.clone(),
    )
    .await
    .unwrap();
    assert_eq!(hook.calls.lock().unwrap()[1].1.seconds, Some((60.0, 90.0)));

    // CSV is text unless a range asks for the table.
    let out = read
        .run(json!({"path": "t.csv"}), ctx.clone())
        .await
        .unwrap();
    assert!(out.content.contains("a,b"), "{}", out.content);
    assert!(out.images.is_empty());
    read.run(json!({"path": "t.csv", "pages": "1-1"}), ctx)
        .await
        .unwrap();
    assert_eq!(hook.calls.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn bad_ranges_and_failures_are_model_errors() {
    let (dir, read) = setup();
    let mut ctx = context(dir.path().to_owned());
    ctx.media = Some(Arc::new(FakeMedia::default()));
    let out = read
        .run(json!({"path": "doc.pdf", "pages": "5-2"}), ctx.clone())
        .await
        .unwrap();
    assert!(
        out.is_error && out.content.contains("pages must look like"),
        "{}",
        out.content
    );

    ctx.media = Some(Arc::new(FakeMedia {
        fail: Some(MediaFailure::Message("pdfium is not installed".into())),
        ..FakeMedia::default()
    }));
    let out = read
        .run(json!({"path": "doc.pdf"}), ctx.clone())
        .await
        .unwrap();
    assert!(out.is_error, "{}", out.content);
    assert!(
        out.content
            .contains("Cannot read doc.pdf: pdfium is not installed"),
        "{}",
        out.content
    );

    ctx.media = Some(Arc::new(FakeMedia {
        fail: Some(MediaFailure::Cancelled),
        ..FakeMedia::default()
    }));
    assert!(read.run(json!({"path": "doc.pdf"}), ctx).await.is_err());
}

#[tokio::test]
async fn without_a_hook_binary_files_are_refused() {
    let (dir, read) = setup();
    let out = read
        .run(json!({"path": "p.png"}), context(dir.path().to_owned()))
        .await
        .unwrap();
    assert!(
        out.is_error && out.content.contains("binary file"),
        "{}",
        out.content
    );
    assert!(out.images.is_empty());
}
