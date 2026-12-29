//! Fakes: a converter that returns fixed parts, a vision fallback that echoes labels, a
//! transcriber with a fixed transcript; and the sample files.

pub mod samples;

use std::path::Path;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::{
    Converted, MediaConverter, MediaError, MediaKind, ModelLimits, Part, Range, Segment,
    Transcriber, Transcript, VisionFallback,
};

/// Returns the file name as one text part.
#[derive(Debug, Default)]
pub struct NameOnlyConverter;

#[async_trait]
impl MediaConverter for NameOnlyConverter {
    async fn convert(
        &self,
        path: &Path,
        _range: &Range,
        _limits: &ModelLimits,
        cancel: CancellationToken,
    ) -> Result<Converted, MediaError> {
        if cancel.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        Ok(Converted {
            kind: MediaKind::Other,
            parts: vec![Part::Text {
                text: path.display().to_string(),
            }],
            omitted: None,
        })
    }
}

/// Describes an image as `an image: <label>`.
#[derive(Debug, Default)]
pub struct LabelVision;

#[async_trait]
impl VisionFallback for LabelVision {
    async fn describe(
        &self,
        image: &Part,
        _cancel: CancellationToken,
    ) -> Result<String, MediaError> {
        match image {
            Part::Image { label, .. } => Ok(format!("an image: {label}")),
            Part::Text { .. } => Err(MediaError::Invalid("not an image".to_owned())),
        }
    }
}

/// Answers every file with the same transcript and records the files it was given.
#[derive(Debug, Default)]
pub struct FixedTranscriber {
    /// The transcript returned.
    pub segments: Vec<(f64, f64, String)>,
    /// Files transcribed (names only).
    pub seen: std::sync::Mutex<Vec<String>>,
}

impl FixedTranscriber {
    /// One transcript of these `(start, end, text)` segments.
    #[must_use]
    pub fn new(segments: &[(f64, f64, &str)]) -> Self {
        Self {
            segments: segments
                .iter()
                .map(|(a, b, t)| (*a, *b, (*t).to_owned()))
                .collect(),
            seen: std::sync::Mutex::default(),
        }
    }
}

#[async_trait]
impl Transcriber for FixedTranscriber {
    async fn transcribe(
        &self,
        path: &Path,
        cancel: CancellationToken,
    ) -> Result<Transcript, MediaError> {
        if cancel.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        if let Ok(mut seen) = self.seen.lock() {
            seen.push(
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
        }
        Ok(Transcript {
            segments: self
                .segments
                .iter()
                .map(|(start, end, text)| Segment {
                    start: *start,
                    end: *end,
                    text: text.clone(),
                })
                .collect(),
            text: String::new(),
        })
    }
}
