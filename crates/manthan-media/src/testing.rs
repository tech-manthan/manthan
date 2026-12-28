//! Fakes: a converter that returns fixed parts, a vision fallback that echoes labels.

use std::path::Path;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::{
    Converted, MediaConverter, MediaError, MediaKind, ModelLimits, Part, Range, VisionFallback,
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
