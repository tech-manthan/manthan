//! Media input for the tools: the agent core puts a [`MediaHook`] in the [`ToolContext`]
//! when `[media]` is on, and `read` and `web_fetch` hand it pictures, PDFs, Office files,
//! spreadsheets, notebooks, audio and video instead of refusing them as binary.
//!
//! The hook lives here as a trait so the tools do not depend on the converters; the core
//! implements it over the media pipeline.

use std::fmt::Write as _;
use std::path::Path;

use async_trait::async_trait;
use manthan_agent_protocol::ImagePart;
use tokio_util::sync::CancellationToken;

use crate::{ToolContext, ToolOutput};

/// Which part of a file to convert.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MediaRange {
    /// Pages, slides, rows or cells, 1-based inclusive.
    pub pages: Option<(u32, u32)>,
    /// Seconds of audio or video.
    pub seconds: Option<(f64, f64)>,
}

/// A converted file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaOutput {
    /// Text for the model, with `[Image: <label>]` where each image goes.
    pub text: String,
    /// The images, in order.
    pub images: Vec<ImagePart>,
    /// What was left out and how to ask for it.
    pub omitted: Option<String>,
}

/// Why a conversion failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaFailure {
    /// Interrupted.
    Cancelled,
    /// A message the model can act on (missing program, damaged file, too large).
    Message(String),
}

/// Converts media for the model.
#[async_trait]
pub trait MediaHook: Send + Sync + 'static {
    /// `true` when `path` (whose first bytes are `head`) is converted instead of read as
    /// text. `ranged`: the call asked for pages or seconds (CSV is read as text otherwise).
    fn converts(&self, path: &Path, head: &[u8], ranged: bool) -> bool;

    /// Converts a file.
    async fn convert_file(
        &self,
        path: &Path,
        range: MediaRange,
        cancel: CancellationToken,
    ) -> Result<MediaOutput, MediaFailure>;

    /// Converts a downloaded body; `None` when its type is not one the hook converts.
    async fn convert_body(
        &self,
        body: Vec<u8>,
        content_type: &str,
        name: &str,
        cancel: CancellationToken,
    ) -> Option<Result<MediaOutput, MediaFailure>>;
}

/// The tool output for a converted file: `header`, the text, the omitted note; the images
/// attached. Long text is spilled like any long output.
///
/// # Errors
/// As [`crate::output::finish`].
pub fn output(
    header: &str,
    media: MediaOutput,
    ctx: &ToolContext,
) -> Result<ToolOutput, crate::ToolError> {
    let mut text = String::new();
    if !header.is_empty() {
        text.push_str(header);
        text.push_str("\n\n");
    }
    text.push_str(media.text.trim_end());
    if let Some(omitted) = &media.omitted {
        let _ = write!(text, "\n\n[Not included: {omitted}]");
    }
    text.push('\n');
    let mut out = crate::output::finish(text, false, ctx)?;
    out.images = media.images;
    Ok(out)
}

/// `"3"` or `"3-7"` (also `3–7`, spaces allowed) as an inclusive range.
///
/// # Errors
/// A message for the model.
pub fn parse_pages(text: &str) -> Result<(u32, u32), String> {
    let text = text.trim();
    let bad = || format!("pages must look like \"3\" or \"3-7\" (1-based), not {text:?}");
    let (a, b) = match text.split_once(['-', '–']) {
        Some((a, b)) => (a.trim(), b.trim()),
        None => (text, text),
    };
    let a: u32 = a.parse().map_err(|_| bad())?;
    let b: u32 = b.parse().map_err(|_| bad())?;
    if a == 0 || b < a {
        return Err(bad());
    }
    Ok((a, b))
}

/// `"30-90"` (seconds) or `"1:30-2:00"` as a range in seconds.
///
/// # Errors
/// A message for the model.
pub fn parse_seconds(text: &str) -> Result<(f64, f64), String> {
    let text = text.trim();
    let bad = || format!("seconds must look like \"30-90\" or \"1:30-2:00\", not {text:?}");
    let (a, b) = text.split_once(['-', '–']).ok_or_else(bad)?;
    let secs = |t: &str| -> Option<f64> {
        let mut total = 0.0;
        for piece in t.trim().split(':') {
            let v: f64 = piece.trim().parse().ok()?;
            if !v.is_finite() || v < 0.0 {
                return None;
            }
            total = total * 60.0 + v;
        }
        Some(total)
    };
    let (a, b) = (secs(a).ok_or_else(bad)?, secs(b).ok_or_else(bad)?);
    if b <= a {
        return Err(bad());
    }
    Ok((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ranges() {
        assert_eq!(parse_pages("3"), Ok((3, 3)));
        assert_eq!(parse_pages(" 2 - 5 "), Ok((2, 5)));
        assert_eq!(parse_pages("2–5"), Ok((2, 5)));
        for bad in ["0", "5-2", "x", "", "1-", "-3"] {
            assert!(parse_pages(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn second_ranges() {
        assert_eq!(parse_seconds("30-90"), Ok((30.0, 90.0)));
        assert_eq!(parse_seconds("1:30-2:00"), Ok((90.0, 120.0)));
        for bad in ["30", "90-30", "a-b", "-1-3", "inf-NaN"] {
            assert!(parse_seconds(bad).is_err(), "{bad}");
        }
    }
}
