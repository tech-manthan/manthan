//! The media contract as other crates see it.

use std::path::Path;

use manthan_media::testing::{LabelVision, NameOnlyConverter};
use manthan_media::{MediaConfig, MediaConverter, ModelLimits, Part, Range, VisionFallback};
use tokio_util::sync::CancellationToken;

#[test]
fn media_is_off_by_default() {
    let c = MediaConfig::default();
    assert!(!c.enabled && !c.vision_fallback && c.vision_model.is_none());
    assert!(serde_json::from_str::<MediaConfig>(r#"{"enable": true}"#).is_err());
}

#[tokio::test]
async fn fakes_convert_and_describe() {
    let out = NameOnlyConverter
        .convert(
            Path::new("deck.pptx"),
            &Range::default(),
            &ModelLimits::default(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.parts.len(), 1);
    let image = Part::Image {
        media_type: "image/png".to_owned(),
        data: String::new(),
        label: "page 1".to_owned(),
    };
    let text = LabelVision
        .describe(&image, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(text, "an image: page 1");
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(
        NameOnlyConverter
            .convert(
                Path::new("x"),
                &Range::default(),
                &ModelLimits::default(),
                cancelled
            )
            .await
            .is_err()
    );
}
