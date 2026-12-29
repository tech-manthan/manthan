//! `[media]` in `config.toml`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// `[media]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MediaConfig {
    /// Convert media files (`read` of images, PDFs, Office files; pasted images). Off by
    /// default: `read` treats them as it does today.
    pub enabled: bool,
    /// Longest image side sent, in pixels (the model's own limit wins when smaller).
    pub max_image_side: u32,
    /// Most images in one message.
    pub max_images: u32,
    /// Largest file converted, in bytes.
    pub max_file_bytes: u64,
    /// PDF pages converted when no range is given.
    pub pdf_default_pages: u32,
    /// Spreadsheet rows shown when no range is given.
    pub table_default_rows: u32,
    /// The pdfium shared library (`None`: look in the usual places).
    pub pdfium_library: Option<PathBuf>,
    /// `ffmpeg` program (`None`: from `PATH`).
    pub ffmpeg: Option<PathBuf>,
    /// whisper.cpp program (`None`: from `PATH`, else the server's transcription endpoint).
    pub whisper: Option<PathBuf>,
    /// whisper.cpp model file.
    pub whisper_model: Option<PathBuf>,
    /// Video: at most one keyframe per this many seconds.
    pub video_frame_interval_secs: f64,
    /// Video: most keyframes.
    pub video_max_frames: u32,
    /// Describe images with a vision model for models without vision.
    pub vision_fallback: bool,
    /// The vision model, `<provider>/<model>` (`None`: no fallback; images are refused with a
    /// note).
    pub vision_model: Option<String>,
    /// Audio and video transcripts through a provider's transcription endpoint (Manthan
    /// Server, OpenAI or a compatible server), `<provider>/<model>`. Used when `whisper` is
    /// unset; `None`: only whisper.cpp transcribes.
    pub transcription_model: Option<String>,
    /// Longest run of one external program (ffmpeg, whisper.cpp), in seconds.
    pub program_timeout_secs: u64,
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_image_side: 1568,
            max_images: 20,
            max_file_bytes: 100 * 1024 * 1024,
            pdf_default_pages: 20,
            table_default_rows: 200,
            pdfium_library: None,
            ffmpeg: None,
            whisper: None,
            whisper_model: None,
            video_frame_interval_secs: 2.0,
            video_max_frames: 24,
            vision_fallback: false,
            vision_model: None,
            transcription_model: None,
            program_timeout_secs: 300,
        }
    }
}
