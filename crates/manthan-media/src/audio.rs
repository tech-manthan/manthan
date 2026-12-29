//! Audio: a transcript with timestamps, from `whisper-cli` (whisper.cpp) run as a program, or
//! from a [`Transcriber`] the agent supplies (Manthan Server's transcription endpoint).
//!
//! With `ffmpeg` available the audio is first turned into 16 kHz mono WAV (and cut to the
//! range asked for), which whisper.cpp reads best; without it, whisper reads wav, mp3, flac and
//! ogg itself.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::program::{self, CommandWrapper, ProgramCall, ffmpeg_file};
use crate::{MediaError, Range};

/// Most bytes of transcript read from `whisper-cli`.
pub const MAX_TRANSCRIPT_BYTES: usize = 8 * 1024 * 1024;

/// One timed piece of a transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    /// Start, in seconds from the start of the file.
    pub start: f64,
    /// End, in seconds.
    pub end: f64,
    /// Text.
    pub text: String,
}

/// A transcript.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transcript {
    /// Timed segments (may be empty when the service gives only text).
    pub segments: Vec<Segment>,
    /// The whole text (used when there are no segments).
    pub text: String,
}

impl Transcript {
    /// Segments moved by `offset` seconds (a cut that started later in the file).
    #[must_use]
    pub fn shifted(mut self, offset: f64) -> Self {
        for s in &mut self.segments {
            s.start += offset;
            s.end += offset;
        }
        self
    }

    /// Only the segments that overlap `span` (seconds).
    #[must_use]
    pub fn within(mut self, span: (f64, f64)) -> Self {
        self.segments.retain(|s| s.end > span.0 && s.start < span.1);
        self
    }

    /// `[mm:ss] text` lines, or the plain text.
    #[must_use]
    pub fn render(&self) -> String {
        if self.segments.is_empty() {
            return self.text.trim().to_owned();
        }
        let mut out = String::new();
        for s in &self.segments {
            let text = s.text.trim();
            if !text.is_empty() {
                let _ = writeln!(out, "[{}] {text}", clock(s.start));
            }
        }
        out.trim_end().to_owned()
    }
}

/// `mm:ss`, or `h:mm:ss` from an hour.
#[must_use]
pub fn clock(seconds: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to >= 0
    let total = seconds.max(0.0).round() as u64;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Transcribes an audio file. The agent supplies one backed by Manthan Server; tests use a
/// fake.
#[async_trait]
pub trait Transcriber: Send + Sync + 'static {
    /// A transcript of `path` (any audio format the service reads).
    ///
    /// # Errors
    /// What went wrong, in words for the model.
    async fn transcribe(
        &self,
        path: &Path,
        cancel: CancellationToken,
    ) -> Result<Transcript, MediaError>;
}

/// Parses `whisper-cli` output lines: `[00:00:01.000 --> 00:00:03.500]  text`.
#[must_use]
pub fn parse_whisper(output: &str) -> Transcript {
    let mut segments = Vec::new();
    let mut plain = String::new();
    for line in output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('[')
            && let Some((times, text)) = rest.split_once(']')
            && let Some((a, b)) = times.split_once("-->")
            && let (Some(start), Some(end)) = (timestamp(a.trim()), timestamp(b.trim()))
        {
            segments.push(Segment {
                start,
                end,
                text: text.trim().to_owned(),
            });
        } else if !line.is_empty() {
            plain.push_str(line);
            plain.push('\n');
        }
    }
    Transcript {
        segments,
        text: plain,
    }
}

/// `hh:mm:ss.mmm` or `mm:ss.mmm` as seconds.
fn timestamp(text: &str) -> Option<f64> {
    let mut total = 0.0;
    for piece in text.split(':') {
        total = total * 60.0 + piece.trim().replace(',', ".").parse::<f64>().ok()?;
    }
    Some(total)
}

/// The programs and model audio needs.
#[derive(Clone)]
pub struct AudioTools {
    /// `ffmpeg`, when found.
    pub ffmpeg: Option<PathBuf>,
    /// `whisper-cli`, when found and wanted.
    pub whisper: Option<PathBuf>,
    /// The Whisper model file.
    pub whisper_model: Option<PathBuf>,
    /// The agent's transcriber (used when `whisper` is unset in config).
    pub transcriber: Option<Arc<dyn Transcriber>>,
    /// Sandbox wrapper for the programs.
    pub wrapper: Option<Arc<dyn CommandWrapper>>,
    /// Timeout per program run.
    pub timeout: Duration,
}

impl AudioTools {
    /// What to install or set when nothing can transcribe.
    #[must_use]
    pub fn missing_message(&self) -> String {
        if self.whisper.is_some() && self.whisper_model.is_none() {
            "transcribing audio needs a Whisper model file: set media.whisper_model (for example \
             ggml-base.en.bin from whisper.cpp)"
                .to_owned()
        } else {
            "transcribing audio needs whisper.cpp (`whisper-cli` on PATH or media.whisper, plus \
             media.whisper_model) or a transcription model on Manthan Server \
             (media.transcription_model)"
                .to_owned()
        }
    }

    fn can_transcribe(&self) -> bool {
        (self.whisper.is_some() && self.whisper_model.is_some()) || self.transcriber.is_some()
    }

    /// Converts `input` to 16 kHz mono WAV in `dir` (cut to `span`), with ffmpeg.
    async fn to_wav(
        &self,
        ffmpeg: &Path,
        input: &Path,
        dir: &Path,
        span: Option<(f64, f64)>,
        cancel: &CancellationToken,
    ) -> Result<PathBuf, MediaError> {
        let out = dir.join("audio.wav");
        let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]
            .map(OsString::from)
            .to_vec();
        args.extend(["-protocol_whitelist", "file"].map(OsString::from));
        if let Some((a, _)) = span {
            args.extend([OsString::from("-ss"), format!("{a:.3}").into()]);
        }
        args.extend([OsString::from("-i"), ffmpeg_file(input)]);
        if let Some((a, b)) = span {
            args.extend([
                OsString::from("-t"),
                format!("{:.3}", (b - a).max(0.1)).into(),
            ]);
        }
        args.extend(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"].map(OsString::from));
        args.push(ffmpeg_file(&out));
        let output = program::run(
            ProgramCall {
                program: ffmpeg.to_owned(),
                args,
                cwd: Some(dir.to_owned()),
                writable: Some(dir.to_owned()),
            },
            self.wrapper.as_ref(),
            self.timeout,
            64 * 1024,
            cancel,
        )
        .await?;
        if !output.success() {
            return Err(MediaError::Invalid(format!(
                "ffmpeg could not read the audio: {}",
                output.stderr_tail()
            )));
        }
        Ok(out)
    }

    async fn whisper_cli(
        &self,
        whisper: &Path,
        model: &Path,
        input: &Path,
        span: Option<(f64, f64)>,
        cancel: &CancellationToken,
    ) -> Result<Transcript, MediaError> {
        let mut args: Vec<OsString> = vec![
            "-m".into(),
            model.as_os_str().to_owned(),
            "-np".into(),
            "-f".into(),
            input.as_os_str().to_owned(),
        ];
        if let Some((a, b)) = span {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
            let (offset, duration) = (
                (a.max(0.0) * 1000.0) as u64,
                ((b - a).max(0.1) * 1000.0) as u64,
            );
            args.extend([
                OsString::from("--offset-t"),
                offset.to_string().into(),
                OsString::from("--duration"),
                duration.to_string().into(),
            ]);
        }
        let output = program::run(
            ProgramCall {
                program: whisper.to_owned(),
                args,
                cwd: None,
                writable: None,
            },
            self.wrapper.as_ref(),
            self.timeout,
            MAX_TRANSCRIPT_BYTES,
            cancel,
        )
        .await?;
        if !output.success() {
            return Err(MediaError::Failed(format!(
                "whisper-cli failed: {}",
                output.stderr_tail()
            )));
        }
        Ok(parse_whisper(&String::from_utf8_lossy(&output.stdout)))
    }

    /// The transcript of `input`, limited to `span` seconds when given. `dir` is a scratch
    /// directory for the converted audio.
    ///
    /// # Errors
    /// `MissingTool` when nothing can transcribe; the program's or service's error otherwise.
    pub async fn transcribe(
        &self,
        input: &Path,
        dir: &Path,
        span: Option<(f64, f64)>,
        cancel: &CancellationToken,
    ) -> Result<Transcript, MediaError> {
        if !self.can_transcribe() {
            return Err(MediaError::MissingTool(self.missing_message()));
        }
        let (audio, cut) = match &self.ffmpeg {
            Some(ffmpeg) => (self.to_wav(ffmpeg, input, dir, span, cancel).await?, true),
            None => (input.to_owned(), false),
        };
        let transcript = match (&self.whisper, &self.whisper_model) {
            (Some(whisper), Some(model)) => {
                let s = if cut { None } else { span };
                self.whisper_cli(whisper, model, &audio, s, cancel).await?
            }
            _ => match &self.transcriber {
                Some(t) => {
                    let t = t.transcribe(&audio, cancel.clone()).await?;
                    if cut || span.is_none() {
                        t
                    } else {
                        // The service got the whole file: keep the part asked for.
                        let span = span.unwrap_or((0.0, f64::MAX));
                        return Ok(t.within(span));
                    }
                }
                None => return Err(MediaError::MissingTool(self.missing_message())),
            },
        };
        Ok(match span {
            Some((a, _)) if cut => transcript.shifted(a),
            _ => transcript,
        })
    }
}

/// Range in seconds from a [`Range`] (start before end, both at least 0).
#[must_use]
pub fn span_of(range: &Range) -> Option<(f64, f64)> {
    range
        .seconds
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .map(|(a, b)| (a.max(0.0), b.max(a.max(0.0) + 0.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_lines_parse_into_segments() {
        let t = parse_whisper(
            "\n[00:00:00.000 --> 00:00:02.500]   Hello there.\n[00:01:05.000 --> 01:00:07.000]  Next.\n",
        );
        assert_eq!(t.segments.len(), 2);
        assert!((t.segments[1].start - 65.0).abs() < 1e-9);
        assert!((t.segments[1].end - 3607.0).abs() < 1e-9);
        assert_eq!(t.render(), "[00:00] Hello there.\n[01:05] Next.");
        let shifted = t.clone().shifted(10.0);
        assert_eq!(shifted.render(), "[00:10] Hello there.\n[01:15] Next.");
        assert_eq!(t.within((60.0, 70.0)).segments.len(), 1);
        let plain = parse_whisper("just text\n");
        assert_eq!(plain.render(), "just text");
    }

    #[test]
    fn clocks_and_spans() {
        assert_eq!(clock(5.4), "00:05");
        assert_eq!(clock(5.6), "00:06");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock(-3.0), "00:00");
        assert_eq!(
            span_of(&Range {
                pages: None,
                seconds: Some((-5.0, 3.0))
            }),
            Some((0.0, 3.0))
        );
        assert_eq!(
            span_of(&Range {
                pages: None,
                seconds: Some((f64::NAN, 3.0))
            }),
            None
        );
    }

    #[tokio::test]
    async fn nothing_to_transcribe_with_names_what_to_install() {
        let tools = AudioTools {
            ffmpeg: None,
            whisper: None,
            whisper_model: None,
            transcriber: None,
            wrapper: None,
            timeout: Duration::from_secs(5),
        };
        let r = tools
            .transcribe(
                Path::new("/x.wav"),
                Path::new("/tmp"),
                None,
                &CancellationToken::new(),
            )
            .await;
        assert!(matches!(r, Err(MediaError::MissingTool(m)) if m.contains("whisper.cpp")));
        let tools = AudioTools {
            whisper: Some(PathBuf::from("/bin/whisper-cli")),
            ..tools
        };
        assert!(tools.missing_message().contains("media.whisper_model"));
    }
}
