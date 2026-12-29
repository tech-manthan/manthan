//! Video through `ffmpeg` (and `ffprobe` beside it): evenly spaced keyframes, at most
//! `media.video_max_frames` and at most one per `media.video_frame_interval_secs`, scaled to
//! the image limit, plus a transcript of the sound track when something can transcribe.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::audio::{AudioTools, clock};
use crate::program::{self, CommandWrapper, ProgramCall, ffmpeg_file};
use crate::{Converted, MediaError, MediaKind, Part, images};

/// What a probe found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Probe {
    /// Length in seconds (`None` when unknown).
    pub duration: Option<f64>,
    /// It has a sound track.
    pub audio: bool,
    /// It has a picture track.
    pub video: bool,
}

/// `ffprobe` next to `ffmpeg`, else on `PATH`.
#[must_use]
pub fn ffprobe_for(ffmpeg: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };
    let sibling = ffmpeg.with_file_name(name);
    if sibling.is_file() {
        return Some(sibling);
    }
    program::find_program(Path::new("ffprobe"))
}

/// Parses `ffprobe -show_entries format=duration:stream=codec_type -of default=nw=1` output.
#[must_use]
pub fn parse_probe(text: &str) -> Probe {
    let mut probe = Probe {
        duration: None,
        audio: false,
        video: false,
    };
    for line in text.lines() {
        match line.trim().split_once('=') {
            Some(("duration", v)) => {
                probe.duration = v
                    .trim()
                    .parse()
                    .ok()
                    .filter(|d: &f64| d.is_finite() && *d >= 0.0);
            }
            Some(("codec_type", "audio")) => probe.audio = true,
            Some(("codec_type", "video")) => probe.video = true,
            _ => {}
        }
    }
    probe
}

/// Settings for one conversion.
pub struct VideoJob<'a> {
    /// `ffmpeg`.
    pub ffmpeg: &'a Path,
    /// Sandbox wrapper.
    pub wrapper: Option<&'a Arc<dyn CommandWrapper>>,
    /// Timeout per program run.
    pub timeout: Duration,
    /// Longest image side.
    pub max_side: u32,
    /// Frames at most.
    pub max_frames: u32,
    /// Seconds between frames, at least.
    pub interval: f64,
    /// Seconds to convert.
    pub span: Option<(f64, f64)>,
    /// Make frames at all (the model can see images, or a fallback describes them).
    pub frames: bool,
    /// Transcription.
    pub audio: &'a AudioTools,
    /// Scratch directory.
    pub dir: &'a Path,
}

async fn probe(
    job: &VideoJob<'_>,
    input: &Path,
    cancel: &CancellationToken,
) -> Result<Probe, MediaError> {
    let Some(ffprobe) = ffprobe_for(job.ffmpeg) else {
        return Ok(Probe {
            duration: None,
            audio: true,
            video: true,
        });
    };
    let args: Vec<OsString> = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-show_entries",
        "format=duration:stream=codec_type",
        "-of",
        "default=nw=1",
    ]
    .map(OsString::from)
    .into_iter()
    .chain([ffmpeg_file(input)])
    .collect();
    let out = program::run(
        ProgramCall {
            program: ffprobe,
            args,
            cwd: None,
            writable: None,
        },
        job.wrapper,
        job.timeout,
        64 * 1024,
        cancel,
    )
    .await?;
    if !out.success() {
        return Err(MediaError::Invalid(format!(
            "ffprobe could not read the video: {}",
            out.stderr_tail()
        )));
    }
    Ok(parse_probe(&String::from_utf8_lossy(&out.stdout)))
}

/// The seconds between frames and how many, for `length` seconds of video.
#[must_use]
pub fn frame_plan(length: Option<f64>, interval: f64, max_frames: u32) -> (f64, u32) {
    let interval = if interval.is_finite() && interval > 0.0 {
        interval
    } else {
        2.0
    };
    let max_frames = max_frames.max(1);
    match length {
        Some(len) if len > 0.0 => {
            let spaced = (len / f64::from(max_frames)).max(interval);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // bounded
            let count = ((len / spaced).ceil() as u32).clamp(1, max_frames);
            (spaced, count)
        }
        _ => (interval, max_frames),
    }
}

async fn frames(
    job: &VideoJob<'_>,
    input: &Path,
    start: f64,
    length: Option<f64>,
    cancel: &CancellationToken,
) -> Result<(Vec<Part>, f64), MediaError> {
    let (spacing, count) = frame_plan(length, job.interval, job.max_frames);
    let side = job.max_side.max(16);
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]
        .map(OsString::from)
        .to_vec();
    args.extend(["-protocol_whitelist", "file"].map(OsString::from));
    if start > 0.0 {
        args.extend([OsString::from("-ss"), format!("{start:.3}").into()]);
    }
    args.extend([OsString::from("-i"), ffmpeg_file(input)]);
    if let Some(len) = length {
        args.extend([OsString::from("-t"), format!("{len:.3}").into()]);
    }
    args.extend([
        OsString::from("-vf"),
        format!(
            "fps=1/{spacing:.3},scale='min({side},iw)':'min({side},ih)':force_original_aspect_ratio=decrease"
        )
        .into(),
        OsString::from("-frames:v"),
        count.to_string().into(),
        OsString::from("-q:v"),
        OsString::from("3"),
    ]);
    args.push(ffmpeg_file(&job.dir.join("frame-%04d.jpg")));
    let out = program::run(
        ProgramCall {
            program: job.ffmpeg.to_owned(),
            args,
            cwd: Some(job.dir.to_owned()),
            writable: Some(job.dir.to_owned()),
        },
        job.wrapper,
        job.timeout,
        64 * 1024,
        cancel,
    )
    .await?;
    if !out.success() {
        return Err(MediaError::Invalid(format!(
            "ffmpeg could not read the video: {}",
            out.stderr_tail()
        )));
    }
    let mut parts = Vec::new();
    for i in 1..=count {
        let path = job.dir.join(format!("frame-{i:04}.jpg"));
        let Ok(bytes) = tokio::fs::read(&path).await else {
            break;
        };
        let at = start + spacing * f64::from(i - 1);
        let label = format!("frame at {}", clock(at));
        let prepared = images::prepare(&bytes, side)?;
        parts.push(prepared.into_part(label));
    }
    Ok((parts, spacing))
}

/// Converts a video.
///
/// # Errors
/// `Invalid` when ffmpeg cannot read it; `Cancelled`.
pub async fn video(
    job: &VideoJob<'_>,
    input: &Path,
    cancel: &CancellationToken,
) -> Result<Converted, MediaError> {
    let info = probe(job, input, cancel).await?;
    let (start, length) = match (job.span, info.duration) {
        (Some((a, b)), Some(d)) => (a.min(d), Some((b.min(d) - a.min(d)).max(0.0))),
        (Some((a, b)), None) => (a, Some(b - a)),
        (None, d) => (0.0, d),
    };
    let mut out = String::new();
    let _ = write!(out, "Video");
    if let Some(d) = info.duration {
        let _ = write!(out, ", {} long", clock(d));
    }
    if job.span.is_some() {
        let _ = write!(
            out,
            "; from {} to {}",
            clock(start),
            clock(start + length.unwrap_or(0.0))
        );
    }
    out.push_str(".\n\n");
    let mut omitted = Vec::new();
    let mut parts = Vec::new();
    if info.video && job.frames && length.is_none_or(|l| l > 0.0) {
        let (frames, spacing) = frames(job, input, start, length, cancel).await?;
        let _ = writeln!(
            out,
            "## Keyframes\n\n{} frames, one every {spacing:.1} s:",
            frames.len()
        );
        for f in &frames {
            if let Part::Image { label, .. } = f {
                let _ = writeln!(out, "[Image: {label}]");
            }
        }
        out.push('\n');
        parts = frames;
    } else if info.video && !job.frames {
        omitted.push(
            "keyframes (the model cannot see images and no vision fallback is set)".to_owned(),
        );
    }
    if info.audio {
        out.push_str("## Transcript\n\n");
        match job.audio.transcribe(input, job.dir, job.span, cancel).await {
            Ok(t) => {
                let text = t.render();
                out.push_str(if text.is_empty() {
                    "(no speech found)"
                } else {
                    &text
                });
                out.push('\n');
            }
            Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
            Err(e) => {
                let _ = writeln!(out, "(no transcript: {e})");
                omitted.push("the transcript".to_owned());
            }
        }
    }
    if let (Some(d), Some((_, b))) = (info.duration, job.span)
        && b < d
    {
        omitted.push(format!("{}–{} (read with seconds)", clock(b), clock(d)));
    }
    let mut all = vec![Part::Text {
        text: out.trim_end().to_owned(),
    }];
    all.extend(parts);
    Ok(Converted {
        kind: MediaKind::Video,
        parts: all,
        omitted: (!omitted.is_empty()).then(|| omitted.join("; ")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_output_parses() {
        let p = parse_probe("codec_type=video\ncodec_type=audio\nduration=12.500000\n");
        assert_eq!(
            p,
            Probe {
                duration: Some(12.5),
                audio: true,
                video: true
            }
        );
        assert_eq!(parse_probe("duration=N/A\n").duration, None);
    }

    #[test]
    fn frames_spread_over_long_videos_and_cap() {
        assert_eq!(frame_plan(Some(10.0), 2.0, 24), (2.0, 5));
        let (spacing, count) = frame_plan(Some(3600.0), 2.0, 24);
        assert_eq!(count, 24);
        assert!((spacing - 150.0).abs() < 1e-9);
        assert_eq!(frame_plan(Some(0.5), 2.0, 24), (2.0, 1));
        assert_eq!(frame_plan(None, 0.0, 0), (2.0, 1));
    }
}
