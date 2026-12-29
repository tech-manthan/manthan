//! Media input: detect a file's kind and convert it into parts a model can read.
//!
//! Contract: `docs/specs/agent-extensions.md` § Media.

pub mod audio;
pub mod config;
pub mod detect;
pub mod images;
pub mod notebook;
pub mod office;
pub mod pdf;
mod pipeline;
pub mod program;
pub mod sheet;
pub mod table;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod video;

use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

pub use audio::{Segment, Transcriber, Transcript};
pub use config::MediaConfig;
pub use detect::{MediaKind, detect};
pub use pipeline::{Pipeline, ToolStatus};
pub use program::{CommandWrapper, ProgramCall};

/// What the model can receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ModelLimits {
    /// It takes image parts.
    pub vision: bool,
    /// Longest image side in pixels.
    pub max_image_side: u32,
    /// Most images in one message.
    pub max_images: u32,
}

/// One part of a converted file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Part {
    /// Text (Markdown).
    Text {
        /// The text.
        text: String,
    },
    /// An image ready to send.
    Image {
        /// `image/png` or `image/jpeg`.
        media_type: String,
        /// Base64.
        data: String,
        /// What it is ("page 3", "frame at 00:42").
        label: String,
    },
}

/// A converted file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Converted {
    /// Kind detected.
    pub kind: MediaKind,
    /// Parts in reading order.
    pub parts: Vec<Part>,
    /// What was left out ("pages 21–80", "rows after 200"), so the model can ask for more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<String>,
}

/// Which part of a file to convert.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Range {
    /// Pages (PDF, slides) or sheets rows, 1-based inclusive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<(u32, u32)>,
    /// Time span in seconds (audio, video).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<(f64, f64)>,
}

/// Errors of conversion.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MediaError {
    /// Not a kind this pipeline reads.
    #[error("unsupported file type: {0}")]
    Unsupported(String),
    /// A needed program or library is missing; the message says what to install or set.
    #[error("{0}")]
    MissingTool(String),
    /// The file is damaged or too large.
    #[error("cannot read the file: {0}")]
    Invalid(String),
    /// Cancelled.
    #[error("cancelled")]
    Cancelled,
    /// An external program failed, timed out or was not allowed to run.
    #[error("{0}")]
    Failed(String),
}

/// Converts files. Blocking work runs in `spawn_blocking`; external programs are killed on
/// `cancel`.
#[async_trait]
pub trait MediaConverter: Send + Sync + 'static {
    /// Converts `path` for a model with `limits`.
    async fn convert(
        &self,
        path: &Path,
        range: &Range,
        limits: &ModelLimits,
        cancel: CancellationToken,
    ) -> Result<Converted, MediaError>;
}

/// Describes images for a model without vision.
#[async_trait]
pub trait VisionFallback: Send + Sync + 'static {
    /// A detailed description with any text in the image (OCR).
    async fn describe(&self, image: &Part, cancel: CancellationToken)
    -> Result<String, MediaError>;
}
