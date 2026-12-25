//! `POST /v1/audio/transcriptions` (multipart): speech to text through a whisper.cpp sidecar.

use serde::{Deserialize, Serialize};

wire_enum! {
    /// `response_format`.
    pub enum TranscriptionFormat {
        /// `{"text": …}` (default).
        Json,
        /// Plain text.
        Text,
        /// With language, duration and segments.
        VerboseJson,
        /// SubRip subtitles.
        Srt,
        /// WebVTT subtitles.
        Vtt,
    }
}

/// The multipart form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TranscriptionUpload {
    /// Audio (flac, mp3, mp4, m4a, ogg, wav, webm), at most `files.max_bytes`.
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = Binary))]
    pub file: String,
    /// A model with the `transcription` capability.
    pub model: String,
    /// ISO 639-1 code; default: detected.
    #[serde(default)]
    pub language: Option<String>,
    /// Text that guides spelling and style.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Output format.
    #[serde(default)]
    pub response_format: Option<TranscriptionFormat>,
    /// 0–1.
    #[serde(default)]
    pub temperature: Option<f32>,
}

/// One timed piece of a verbose transcription.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TranscriptionSegment {
    /// From 0.
    pub id: u32,
    /// Seconds.
    pub start: f64,
    /// Seconds.
    pub end: f64,
    /// Text.
    pub text: String,
}

/// `json` and `verbose_json` answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Transcription {
    /// The text.
    pub text: String,
    /// `verbose_json`: detected language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// `verbose_json`: seconds of audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// `verbose_json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<Vec<TranscriptionSegment>>,
}
