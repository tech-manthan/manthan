//! Every converter through the [`Pipeline`], on the committed samples in `tests/samples/`.
//!
//! PDF needs pdfium (`MANTHAN_TEST_PDFIUM_LIBRARY`, else the usual places), video needs
//! ffmpeg, the real transcript needs whisper.cpp and a model (`MANTHAN_TEST_WHISPER_MODEL`,
//! else `models/ggerganov__whisper.cpp__ggml-base.en.bin` in this checkout or one above it).
//! Each such test skips with a message when its tool is missing, and fails instead when
//! `MANTHAN_TEST_MEDIA_REQUIRE=1`.

#![allow(clippy::assert_is_empty, clippy::many_single_char_names)] // readable checks of outputs

use std::path::{Path, PathBuf};
use std::sync::Arc;

use manthan_media::program::find_program;
use manthan_media::testing::FixedTranscriber;
use manthan_media::{
    Converted, MediaConfig, MediaConverter, MediaError, MediaKind, ModelLimits, Part, Pipeline,
    Range,
};
use tokio_util::sync::CancellationToken;

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/samples")
        .join(name)
}

fn required() -> bool {
    std::env::var_os("MANTHAN_TEST_MEDIA_REQUIRE").is_some_and(|v| v == "1")
}

/// `true` when the test should go on; else it says why it skips (or fails when required).
fn have(ok: bool, what: &str) -> bool {
    if !ok {
        assert!(
            !required(),
            "{what} is missing and MANTHAN_TEST_MEDIA_REQUIRE=1 (see docs/ops/agent-test-setup.md)"
        );
        eprintln!("SKIP: {what} is missing (see docs/ops/agent-test-setup.md)");
    }
    ok
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".manthan"))
}

fn config() -> MediaConfig {
    MediaConfig {
        enabled: true,
        pdfium_library: std::env::var_os("MANTHAN_TEST_PDFIUM_LIBRARY").map(PathBuf::from),
        ..MediaConfig::default()
    }
}

fn pipeline(config: MediaConfig) -> Pipeline {
    let p = Pipeline::new(config);
    match home() {
        Some(h) => p.with_home(h),
        None => p,
    }
}

fn whisper_model() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MANTHAN_TEST_WHISPER_MODEL") {
        return Some(PathBuf::from(p));
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|a| a.join("models/ggerganov__whisper.cpp__ggml-base.en.bin"))
        .find(|p| p.is_file())
}

const VISION: ModelLimits = ModelLimits {
    vision: true,
    max_image_side: 0,
    max_images: 0,
};

const BLIND: ModelLimits = ModelLimits {
    vision: false,
    max_image_side: 0,
    max_images: 0,
};

async fn convert(p: &Pipeline, name: &str, range: Range, limits: &ModelLimits) -> Converted {
    p.convert(&sample(name), &range, limits, CancellationToken::new())
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn text(c: &Converted) -> String {
    c.parts
        .iter()
        .filter_map(|p| match p {
            Part::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn images(c: &Converted) -> Vec<(&str, &str)> {
    c.parts
        .iter()
        .filter_map(|p| match p {
            Part::Image {
                media_type, label, ..
            } => Some((media_type.as_str(), label.as_str())),
            _ => None,
        })
        .collect()
}

fn pages(a: u32, b: u32) -> Range {
    Range {
        pages: Some((a, b)),
        seconds: None,
    }
}

#[tokio::test]
async fn images_of_every_format_are_sent_or_described() {
    let p = pipeline(config());
    for name in ["picture.png", "picture.jpg", "picture.gif", "picture.webp"] {
        let c = convert(&p, name, Range::default(), &VISION).await;
        assert!(c.kind.is_image(), "{name}");
        assert_eq!(images(&c).len(), 1, "{name}");
        assert!(text(&c).starts_with(&format!("Image {name} (")), "{name}");
        let blind = convert(&p, name, Range::default(), &BLIND).await;
        assert!(images(&blind).is_empty());
        assert!(blind.omitted.unwrap().contains("cannot see images"));
    }
    let small = pipeline(MediaConfig {
        max_image_side: 100,
        ..config()
    });
    let c = convert(&small, "picture.png", Range::default(), &VISION).await;
    assert!(
        text(&c).contains("100×75, resized from 320×240"),
        "{}",
        text(&c)
    );
    // The model's own limit wins when it is smaller.
    let c = convert(
        &p,
        "picture.png",
        Range::default(),
        &ModelLimits {
            vision: true,
            max_image_side: 64,
            max_images: 0,
        },
    )
    .await;
    assert!(text(&c).contains("64×48"), "{}", text(&c));
}

#[tokio::test]
async fn word_documents_keep_headings_lists_tables_and_pictures() {
    let p = pipeline(config());
    let c = convert(&p, "report.docx", Range::default(), &VISION).await;
    assert_eq!(c.kind, MediaKind::Docx);
    let t = text(&c);
    for want in [
        "# Quarterly Garden Report",
        "## Harvest",
        "more than last year & the beans",
        "- Tomatoes: 42 kg",
        "| Crop | Weight |\n|---|---|\n| Tomatoes | 42 |",
        "[Image: picture 1 (word/media/image1.png)]",
        "### Watering",
        "Every Tuesday\tand Friday.",
    ] {
        assert!(t.contains(want), "missing {want:?} in\n{t}");
    }
    assert_eq!(
        images(&c),
        vec![("image/png", "picture 1 (word/media/image1.png)")]
    );
    let blind = convert(&p, "report.docx", Range::default(), &BLIND).await;
    assert!(images(&blind).is_empty());
    assert_eq!(
        blind.omitted.as_deref(),
        Some("1 pictures (the image limit was reached)")
    );
}

#[tokio::test]
async fn slides_follow_the_presentation_order_with_notes_and_ranges() {
    let p = pipeline(config());
    let c = convert(&p, "deck.pptx", Range::default(), &VISION).await;
    let t = text(&c);
    assert!(t.starts_with("Presentation with 3 slides."), "{t}");
    let welcome = t.find("Welcome to the garden plan").unwrap();
    let beans = t.find("Plant beans in May & June").unwrap();
    let harvest = t.find("Harvest in September").unwrap();
    assert!(
        welcome < beans && beans < harvest,
        "order from presentation.xml:\n{t}"
    );
    assert!(
        t.contains("Notes: Say hello to everyone.")
            && !t.contains("Notes: Say hello to everyone. 1"),
        "{t}"
    );
    assert_eq!(images(&c), vec![("image/png", "slide 1, picture 1")]);
    let two = convert(&p, "deck.pptx", pages(2, 2), &VISION).await;
    let t = text(&two);
    assert!(t.contains("## Slide 2") && !t.contains("Welcome"), "{t}");
    assert_eq!(
        two.omitted.as_deref(),
        Some("slides 3–3 (read with pages \"3-3\"); slides 1–1")
    );
}

#[tokio::test]
async fn spreadsheets_in_every_format_show_schema_and_rows() {
    let p = pipeline(config());
    for name in ["table.xlsx", "table.xls", "table.ods"] {
        let c = convert(&p, name, Range::default(), &VISION).await;
        assert_eq!(c.kind, MediaKind::Xlsx, "{name}");
        let t = text(&c);
        assert!(t.contains("## Sheet Crops"), "{name}:\n{t}");
        assert!(t.contains("3 rows × 4 columns"), "{name}:\n{t}");
        assert!(t.contains("- crop: text\n- kg: number"), "{name}:\n{t}");
        assert!(t.contains("- planted: date"), "{name}:\n{t}");
        assert!(t.contains("| Tomatoes | 42 | 2026-04-01"), "{name}:\n{t}");
        assert!(t.contains("| Peas | 8.5 |"), "{name}:\n{t}");
    }
    let c = convert(&p, "table.xlsx", Range::default(), &VISION).await;
    assert!(text(&c).contains("Workbook with 2 sheet(s): Crops, Notes"));
    assert!(text(&c).contains("| Water \\| weekly |"), "{}", text(&c));
    let small = pipeline(MediaConfig {
        table_default_rows: 2,
        ..config()
    });
    let c = convert(&small, "table.csv", Range::default(), &VISION).await;
    assert_eq!(c.kind, MediaKind::Csv);
    assert!(!text(&c).contains("Peas"));
    assert_eq!(
        c.omitted.as_deref(),
        Some("rows 3–3 (read with pages \"3-3\")")
    );
    let c = convert(&small, "table.csv", pages(3, 3), &VISION).await;
    assert!(text(&c).contains("| Peas |") && !text(&c).contains("| Beans |"));
}

#[tokio::test]
async fn notebooks_show_cells_outputs_and_output_images() {
    let p = pipeline(config());
    let c = convert(&p, "notebook.ipynb", Range::default(), &VISION).await;
    assert_eq!(c.kind, MediaKind::Notebook);
    let t = text(&c);
    for want in [
        "Notebook with 4 cells (python)",
        "## Cell 1 (markdown)\n# Garden numbers\nTotals per crop.",
        "```python\nkg = {'tomatoes': 42, 'beans': 17}\nprint(sum(kg.values()))\n```",
        "Output (stdout):\n```\n59\n```",
        "[Image: output of cell 3]",
        "Error: KeyError: 'peas'\n```\nKeyError: 'peas'\n```",
    ] {
        assert!(t.contains(want), "missing {want:?} in\n{t}");
    }
    assert_eq!(images(&c), vec![("image/png", "output of cell 3")]);
}

#[tokio::test]
async fn limits_and_damaged_files_are_errors_not_panics() {
    let p = pipeline(MediaConfig {
        max_file_bytes: 100,
        ..config()
    });
    let r = p
        .convert(
            &sample("picture.jpg"),
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(MediaError::Invalid(m)) if m.contains("media.max_file_bytes")));

    let p = pipeline(config());
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in [
        ("broken.docx", b"PK\x03\x04 not really".to_vec()),
        ("broken.png", b"\x89PNG\r\n\x1a\nbroken".to_vec()),
        ("broken.ipynb", b"{\"cells\": ".to_vec()),
        ("broken.xlsx", b"PK\x03\x04".to_vec()),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let r = p
            .convert(&path, &Range::default(), &VISION, CancellationToken::new())
            .await;
        assert!(matches!(r, Err(MediaError::Invalid(_))), "{name}: {r:?}");
    }
    let text_file = dir.path().join("notes.txt");
    std::fs::write(&text_file, "plain").unwrap();
    let r = p
        .convert(
            &text_file,
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(MediaError::Unsupported(_))), "{r:?}");
    let r = p
        .convert(
            dir.path(),
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(MediaError::Invalid(_))), "{r:?}");
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let r = p
        .convert(
            &sample("picture.png"),
            &Range::default(),
            &VISION,
            cancelled,
        )
        .await;
    assert_eq!(r, Err(MediaError::Cancelled));
}

#[tokio::test]
async fn a_zip_bomb_entry_is_refused() {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("word/document.xml", options).unwrap();
    let zeros = vec![b' '; 1024 * 1024];
    for _ in 0..70 {
        zip.write_all(&zeros).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    assert!(bytes.len() < 1024 * 1024, "the bomb itself is small");
    let p = pipeline(config());
    let r = p
        .convert_bytes(
            bytes,
            "bomb.docx",
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(MediaError::Invalid(m)) if m.contains("inflates to more than")));
}

#[tokio::test]
async fn bytes_without_a_file_convert_by_content() {
    let p = pipeline(config());
    let png = std::fs::read(sample("picture.png")).unwrap();
    let c = p
        .convert_bytes(
            png,
            "pasted",
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(c.kind, MediaKind::Png);
    let csv = std::fs::read(sample("table.csv")).unwrap();
    let c = p
        .convert_bytes(
            csv,
            "data.csv",
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(text(&c).contains("| Beans | 17 |"));
}

#[tokio::test]
async fn pdf_pages_text_images_and_ranges() {
    let p = pipeline(config());
    if !have(p.status().pdfium, "the pdfium library") {
        return;
    }
    let c = convert(&p, "pages.pdf", Range::default(), &VISION).await;
    assert_eq!(c.kind, MediaKind::Pdf);
    let t = text(&c);
    assert!(t.starts_with("PDF with 3 page(s)."), "{t}");
    assert!(
        t.contains("## Page 1\n\nPage one says hello from the sample PDF."),
        "{t}"
    );
    assert!(t.contains("[Image: page 2]"), "{t}");
    assert!(t.contains("Page three closes the sample."), "{t}");
    let imgs = images(&c);
    assert_eq!(imgs.len(), 1, "only the picture page is rendered: {imgs:?}");
    assert_eq!(imgs[0].1, "page 2");
    assert!(c.omitted.is_none());

    let one = convert(&p, "pages.pdf", pages(3, 9), &VISION).await;
    assert!(!text(&one).contains("Page one") && text(&one).contains("Page three"));
    assert_eq!(one.omitted.as_deref(), Some("pages 1–2"));
    let first = pipeline(MediaConfig {
        pdf_default_pages: 1,
        ..config()
    });
    let c = convert(&first, "pages.pdf", Range::default(), &VISION).await;
    assert_eq!(
        c.omitted.as_deref(),
        Some("pages 2–3 (read with pages \"2-2\")")
    );
    let blind = convert(&p, "pages.pdf", Range::default(), &BLIND).await;
    assert!(images(&blind).is_empty());
    let capped = convert(
        &p,
        "pages.pdf",
        Range::default(),
        &ModelLimits {
            vision: true,
            max_image_side: 0,
            max_images: 0,
        },
    )
    .await;
    assert_eq!(images(&capped).len(), 1);
    let none = pipeline(MediaConfig {
        max_images: 0,
        ..config()
    });
    let c = convert(&none, "pages.pdf", Range::default(), &VISION).await;
    assert!(c.omitted.unwrap().contains("page images of 2"));

    let r = p
        .convert_bytes(
            b"%PDF-1.4 broken".to_vec(),
            "x.pdf",
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(MediaError::Invalid(_))), "{r:?}");
}

#[tokio::test]
async fn a_missing_pdfium_says_what_to_install() {
    // This process may already have bound a real pdfium in another test; this checks the
    // message when nothing is found, without binding.
    let msg = manthan_media::pdf::missing_message(&manthan_media::pdf::candidates(
        Some(Path::new("/nowhere/libpdfium.dylib")),
        None,
    ));
    assert!(
        msg.contains("pdfium") && msg.contains("media.pdfium_library"),
        "{msg}"
    );
}

#[tokio::test]
async fn audio_through_a_transcription_service() {
    let fake = Arc::new(FixedTranscriber::new(&[
        (0.0, 1.5, "hello"),
        (65.0, 70.0, "later part"),
    ]));
    let p = pipeline(MediaConfig {
        ffmpeg: Some(PathBuf::from("/nowhere/ffmpeg")),
        ..config()
    })
    .with_transcriber(fake.clone());
    let c = convert(&p, "speech.mp3", Range::default(), &VISION).await;
    assert_eq!(c.kind, MediaKind::Audio);
    assert_eq!(
        text(&c),
        "Transcript of speech.mp3:\n\n[00:00] hello\n[01:05] later part"
    );
    assert_eq!(fake.seen.lock().unwrap().as_slice(), ["speech.mp3"]);
    // Without ffmpeg to cut, the range is applied to the service's segments.
    let c = convert(
        &p,
        "speech.mp3",
        Range {
            pages: None,
            seconds: Some((60.0, 80.0)),
        },
        &VISION,
    )
    .await;
    assert!(text(&c).ends_with("[01:05] later part") && !text(&c).contains("hello"));

    let none = pipeline(MediaConfig {
        whisper: Some(PathBuf::from("/nowhere/whisper-cli")),
        ..config()
    });
    let r = none
        .convert(
            &sample("speech.mp3"),
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(MediaError::MissingTool(_))), "{r:?}");
}

#[tokio::test]
async fn audio_through_whisper_cpp() {
    let model = whisper_model();
    let whisper = find_program(Path::new("whisper-cli"));
    // Whisper runs locally only (CI has no model): required with its own variable.
    if model.is_none() || whisper.is_none() {
        assert!(
            std::env::var_os("MANTHAN_TEST_WHISPER_REQUIRE").is_none_or(|v| v != "1"),
            "whisper-cli or the Whisper model is missing and MANTHAN_TEST_WHISPER_REQUIRE=1"
        );
        eprintln!(
            "SKIP: whisper-cli and a Whisper model are missing (see docs/ops/agent-test-setup.md)"
        );
        return;
    }
    let p = pipeline(MediaConfig {
        whisper_model: model,
        ..config()
    });
    let c = convert(&p, "speech.mp3", Range::default(), &VISION).await;
    let t = text(&c).to_lowercase();
    assert!(t.starts_with("transcript of speech.mp3:"), "{t}");
    assert!(t.contains("[00:00]") && t.contains("pipeline"), "{t}");
}

#[tokio::test]
async fn video_keyframes_and_transcript() {
    let ffmpeg = find_program(Path::new("ffmpeg"));
    if !have(ffmpeg.is_some(), "ffmpeg") {
        return;
    }
    let fake = Arc::new(FixedTranscriber::new(&[(0.2, 2.0, "the sound track")]));
    let p = pipeline(MediaConfig {
        video_frame_interval_secs: 1.0,
        ..config()
    })
    .with_transcriber(fake.clone());
    let c = convert(&p, "clip.mp4", Range::default(), &VISION).await;
    assert_eq!(c.kind, MediaKind::Video);
    let t = text(&c);
    assert!(t.starts_with("Video, 00:03 long."), "{t}");
    assert!(t.contains("3 frames, one every 1.0 s"), "{t}");
    assert!(t.contains("[Image: frame at 00:02]"), "{t}");
    assert!(
        t.contains("## Transcript\n\n[00:00] the sound track"),
        "{t}"
    );
    let imgs = images(&c);
    assert_eq!(imgs.len(), 3);
    assert!(imgs.iter().all(|(m, _)| *m == "image/jpeg"));
    // The service got 16 kHz WAV made by ffmpeg.
    assert_eq!(fake.seen.lock().unwrap().as_slice(), ["audio.wav"]);

    let capped = pipeline(MediaConfig {
        video_max_frames: 2,
        video_frame_interval_secs: 0.5,
        ..config()
    });
    let c = convert(&capped, "clip.mp4", Range::default(), &VISION).await;
    assert_eq!(images(&c).len(), 2);
    assert!(
        c.omitted.unwrap().contains("the transcript")
            || find_program(Path::new("whisper-cli")).is_some()
    );

    let blind = convert(&p, "clip.mp4", Range::default(), &BLIND).await;
    assert!(images(&blind).is_empty());
    assert!(blind.omitted.unwrap().contains("keyframes"));

    let part = convert(
        &p,
        "clip.mp4",
        Range {
            pages: None,
            seconds: Some((1.0, 2.0)),
        },
        &VISION,
    )
    .await;
    assert!(
        text(&part).contains("from 00:01 to 00:02"),
        "{}",
        text(&part)
    );
    assert_eq!(images(&part).len(), 1);
    assert!(part.omitted.unwrap().contains("00:02–00:03"));

    let missing = pipeline(MediaConfig {
        ffmpeg: Some(PathBuf::from("/nowhere/ffmpeg")),
        ..config()
    });
    let r = missing
        .convert(
            &sample("clip.mp4"),
            &Range::default(),
            &VISION,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(MediaError::MissingTool(m)) if m.contains("ffmpeg")));

    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.mp4");
    std::fs::write(&bad, b"\0\0\0\x20ftypisom not a video").unwrap();
    let r = p
        .convert(&bad, &Range::default(), &VISION, CancellationToken::new())
        .await;
    assert!(matches!(r, Err(MediaError::Invalid(_))), "{r:?}");
}

#[tokio::test]
async fn audio_cut_by_ffmpeg_before_transcription() {
    if !have(find_program(Path::new("ffmpeg")).is_some(), "ffmpeg") {
        return;
    }
    let fake = Arc::new(FixedTranscriber::new(&[(0.0, 1.0, "cut part")]));
    let p = pipeline(config()).with_transcriber(fake.clone());
    let c = convert(
        &p,
        "speech.mp3",
        Range {
            pages: None,
            seconds: Some((1.0, 2.0)),
        },
        &VISION,
    )
    .await;
    // Times are moved back to the file's own clock.
    assert_eq!(
        text(&c),
        "Transcript of speech.mp3 from 00:01 to 00:02:\n\n[00:01] cut part"
    );
}
