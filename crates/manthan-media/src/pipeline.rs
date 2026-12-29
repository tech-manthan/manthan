//! The [`Pipeline`]: the [`MediaConverter`] the agent uses. It checks the size, detects the
//! kind and hands the file to the converter for it, within the budgets of `[media]`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::audio::{AudioTools, span_of};
use crate::program::{CommandWrapper, find_program};
use crate::video::{VideoJob, video};
use crate::{
    Converted, MediaConfig, MediaConverter, MediaError, MediaKind, ModelLimits, Part, Range,
    Transcriber, detect, images, notebook, office, pdf, sheet,
};

/// Bytes read to detect a file's kind.
const HEAD_BYTES: usize = 64;

/// Converts files with the converters of this crate.
#[derive(Clone)]
pub struct Pipeline {
    config: MediaConfig,
    home: Option<PathBuf>,
    transcriber: Option<Arc<dyn Transcriber>>,
    wrapper: Option<Arc<dyn CommandWrapper>>,
}

/// Which external pieces are there (for `/doctor` and the docs' checks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStatus {
    /// A pdfium library could be bound.
    pub pdfium: bool,
    /// `ffmpeg`.
    pub ffmpeg: Option<PathBuf>,
    /// `whisper-cli`.
    pub whisper: Option<PathBuf>,
    /// The Whisper model file exists.
    pub whisper_model: bool,
    /// A transcription service is set.
    pub transcriber: bool,
}

impl std::fmt::Debug for Pipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pipeline")
            .field("config", &self.config)
            .field("home", &self.home)
            .field("transcriber", &self.transcriber.is_some())
            .field("wrapper", &self.wrapper.is_some())
            .finish()
    }
}

impl Pipeline {
    /// A pipeline with `config`.
    #[must_use]
    pub fn new(config: MediaConfig) -> Self {
        Self {
            config,
            home: None,
            transcriber: None,
            wrapper: None,
        }
    }

    /// Also looks for pdfium in `<home>/lib/pdfium/`.
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Transcribes with `transcriber` when `media.whisper` is unset.
    #[must_use]
    pub fn with_transcriber(mut self, transcriber: Arc<dyn Transcriber>) -> Self {
        self.transcriber = Some(transcriber);
        self
    }

    /// Starts every external program through `wrapper` (the OS sandbox).
    #[must_use]
    pub fn with_command_wrapper(mut self, wrapper: Arc<dyn CommandWrapper>) -> Self {
        self.wrapper = Some(wrapper);
        self
    }

    /// The settings.
    #[must_use]
    pub fn config(&self) -> &MediaConfig {
        &self.config
    }

    fn max_side(&self, limits: &ModelLimits) -> u32 {
        let own = self.config.max_image_side.max(16);
        if limits.max_image_side > 0 {
            own.min(limits.max_image_side)
        } else {
            own
        }
    }

    fn max_images(&self, limits: &ModelLimits) -> u32 {
        let own = self.config.max_images;
        if limits.max_images > 0 {
            own.min(limits.max_images)
        } else {
            own
        }
    }

    fn pdfium_candidates(&self) -> Vec<Option<PathBuf>> {
        pdf::candidates(self.config.pdfium_library.as_deref(), self.home.as_deref())
    }

    fn ffmpeg(&self) -> Option<PathBuf> {
        find_program(self.config.ffmpeg.as_deref().unwrap_or(Path::new("ffmpeg")))
    }

    fn audio_tools(&self) -> AudioTools {
        // An explicit `whisper` wins; else the transcription service; else `whisper-cli` on
        // PATH.
        let whisper = match &self.config.whisper {
            Some(p) => find_program(p),
            None if self.transcriber.is_some() => None,
            None => find_program(Path::new("whisper-cli")),
        };
        AudioTools {
            ffmpeg: self.ffmpeg(),
            whisper,
            whisper_model: self.config.whisper_model.clone().filter(|p| p.is_file()),
            transcriber: self.transcriber.clone(),
            wrapper: self.wrapper.clone(),
            timeout: Duration::from_secs(self.config.program_timeout_secs.max(1)),
        }
    }

    /// What is installed.
    #[must_use]
    pub fn status(&self) -> ToolStatus {
        let audio = self.audio_tools();
        ToolStatus {
            pdfium: pdf::available(&self.pdfium_candidates()),
            ffmpeg: audio.ffmpeg,
            whisper: audio.whisper,
            whisper_model: audio.whisper_model.is_some(),
            transcriber: audio.transcriber.is_some(),
        }
    }

    /// Converts bytes that came without a file (a download, a pasted image). `name` gives the
    /// extension when the first bytes do not tell the kind.
    ///
    /// # Errors
    /// As [`MediaConverter::convert`].
    pub async fn convert_bytes(
        &self,
        bytes: Vec<u8>,
        name: &str,
        range: &Range,
        limits: &ModelLimits,
        cancel: CancellationToken,
    ) -> Result<Converted, MediaError> {
        self.check_size(bytes.len() as u64)?;
        let kind = detect(Path::new(name), &bytes[..bytes.len().min(HEAD_BYTES)]);
        if matches!(kind, MediaKind::Audio | MediaKind::Video) {
            let dir = scratch()?;
            let safe: String = Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()) && e.len() <= 8)
                .map_or_else(|| "bin".to_owned(), str::to_owned);
            let path = dir.path().join(format!("input.{safe}"));
            tokio::fs::write(&path, &bytes)
                .await
                .map_err(|e| MediaError::Invalid(format!("writing a scratch file: {e}")))?;
            return self
                .timed(kind, &path, name, range, limits, &cancel, dir.path())
                .await;
        }
        self.in_memory(kind, bytes, name, range, limits, cancel)
            .await
    }

    fn check_size(&self, len: u64) -> Result<(), MediaError> {
        if len > self.config.max_file_bytes {
            return Err(MediaError::Invalid(format!(
                "the file is {len} bytes, more than media.max_file_bytes ({})",
                self.config.max_file_bytes
            )));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // one call site per entry point
    async fn timed(
        &self,
        kind: MediaKind,
        path: &Path,
        name: &str,
        range: &Range,
        limits: &ModelLimits,
        cancel: &CancellationToken,
        dir: &Path,
    ) -> Result<Converted, MediaError> {
        let audio = self.audio_tools();
        let span = span_of(range);
        if kind == MediaKind::Audio {
            let transcript = audio.transcribe(path, dir, span, cancel).await?;
            let text = transcript.render();
            let mut out = format!("Transcript of {name}");
            if let Some((a, b)) = span {
                let _ = write!(
                    out,
                    " from {} to {}",
                    crate::audio::clock(a),
                    crate::audio::clock(b)
                );
            }
            out.push_str(":\n\n");
            out.push_str(if text.is_empty() {
                "(no speech found)"
            } else {
                &text
            });
            return Ok(Converted {
                kind,
                parts: vec![Part::Text { text: out }],
                omitted: None,
            });
        }
        let ffmpeg = self.ffmpeg().ok_or_else(|| {
            MediaError::MissingTool(
                "reading video needs ffmpeg (on PATH, or set media.ffmpeg)".to_owned(),
            )
        })?;
        let job = VideoJob {
            ffmpeg: &ffmpeg,
            wrapper: self.wrapper.as_ref(),
            timeout: audio.timeout,
            max_side: self.max_side(limits),
            max_frames: self
                .config
                .video_max_frames
                .min(self.max_images(limits).max(1)),
            interval: self.config.video_frame_interval_secs,
            span,
            frames: limits.vision && self.max_images(limits) > 0,
            audio: &audio,
            dir,
        };
        video(&job, path, cancel).await
    }

    async fn in_memory(
        &self,
        kind: MediaKind,
        bytes: Vec<u8>,
        name: &str,
        range: &Range,
        limits: &ModelLimits,
        cancel: CancellationToken,
    ) -> Result<Converted, MediaError> {
        let side = self.max_side(limits);
        let max_images = if limits.vision {
            self.max_images(limits)
        } else {
            0
        };
        let config = self.config.clone();
        let candidates = self.pdfium_candidates();
        let range = range.clone();
        let name = name.to_owned();
        let vision = limits.vision;
        let tsv = Path::new(&name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tsv"));
        let work = tokio::task::spawn_blocking(move || -> Result<Converted, MediaError> {
            match kind {
                k if k.is_image() => image_file(&bytes, &name, side, vision, k),
                MediaKind::Pdf => pdf::pdf(
                    bytes,
                    &candidates,
                    &range,
                    config.pdf_default_pages,
                    side,
                    max_images,
                    vision,
                ),
                MediaKind::Docx => office::docx(bytes, side, max_images),
                MediaKind::Pptx => {
                    office::pptx(bytes, &range, config.pdf_default_pages, side, max_images)
                }
                MediaKind::Xlsx => sheet::workbook(bytes, &range, config.table_default_rows),
                MediaKind::Csv => Ok(sheet::csv(&bytes, tsv, &range, config.table_default_rows)),
                MediaKind::Notebook => notebook::notebook(&bytes, &range, side, max_images),
                _ => Err(MediaError::Unsupported(format!(
                    "{name} is not an image, PDF, Office file, spreadsheet, notebook, audio or video file"
                ))),
            }
        });
        tokio::select! {
            () = cancel.cancelled() => Err(MediaError::Cancelled),
            joined = work => joined.map_err(|e| MediaError::Invalid(format!("conversion failed: {e}")))?,
        }
    }
}

fn scratch() -> Result<tempfile::TempDir, MediaError> {
    tempfile::Builder::new()
        .prefix("manthan-media-")
        .tempdir()
        .map_err(|e| MediaError::Invalid(format!("cannot make a scratch directory: {e}")))
}

fn image_file(
    bytes: &[u8],
    name: &str,
    side: u32,
    vision: bool,
    kind: MediaKind,
) -> Result<Converted, MediaError> {
    let prepared = images::prepare(bytes, side)?;
    let mut parts = vec![Part::Text {
        text: format!("Image {name} ({}).", prepared.size_note()),
    }];
    let mut omitted = None;
    if vision {
        parts.push(prepared.into_part(name.to_owned()));
    } else {
        omitted = Some(
            "the picture itself (this model cannot see images and no vision fallback is set)"
                .to_owned(),
        );
    }
    Ok(Converted {
        kind,
        parts,
        omitted,
    })
}

#[async_trait]
impl MediaConverter for Pipeline {
    async fn convert(
        &self,
        path: &Path,
        range: &Range,
        limits: &ModelLimits,
        cancel: CancellationToken,
    ) -> Result<Converted, MediaError> {
        if cancel.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let meta = tokio::fs::metadata(path)
            .await
            .map_err(|e| MediaError::Invalid(format!("{}: {e}", path.display())))?;
        if !meta.is_file() {
            return Err(MediaError::Invalid(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        self.check_size(meta.len())?;
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let mut head = [0u8; HEAD_BYTES];
        let n = {
            use tokio::io::AsyncReadExt as _;
            let mut file = tokio::fs::File::open(path)
                .await
                .map_err(|e| MediaError::Invalid(format!("{name}: {e}")))?;
            let mut filled = 0;
            while filled < HEAD_BYTES {
                match file.read(&mut head[filled..]).await {
                    Ok(0) => break,
                    Ok(k) => filled += k,
                    Err(e) => return Err(MediaError::Invalid(format!("{name}: {e}"))),
                }
            }
            filled
        };
        let kind = detect(path, &head[..n]);
        match kind {
            MediaKind::Audio | MediaKind::Video => {
                let dir = scratch()?;
                let absolute = std::path::absolute(path)
                    .map_err(|e| MediaError::Invalid(format!("{name}: {e}")))?;
                self.timed(kind, &absolute, &name, range, limits, &cancel, dir.path())
                    .await
            }
            MediaKind::Other => Err(MediaError::Unsupported(format!(
                "{name} is not a media file this pipeline reads"
            ))),
            _ => {
                let bytes = tokio::fs::read(path)
                    .await
                    .map_err(|e| MediaError::Invalid(format!("{name}: {e}")))?;
                // The file may have grown since the size check.
                self.check_size(bytes.len() as u64)?;
                self.in_memory(kind, bytes, &name, range, limits, cancel)
                    .await
            }
        }
    }
}
