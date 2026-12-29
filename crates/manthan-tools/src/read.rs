//! `read`: a window of a text file (or a spilled output) with line numbers.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::output::{handle_path, model_error, ok};
use crate::state::FileState;
use crate::{
    PathAccess, PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input, paths,
};

/// Bytes looked at for a NUL byte to call a file binary.
const BINARY_SNIFF_BYTES: usize = 8192;

const DESCRIPTION: &str = "Read a text file. Returns lines as `<line number>\\t<text>` (numbers \
start at 1; the number and tab are not part of the file). By default the first lines up to a \
limit are returned; use `offset` (first line, 1-based) and `limit` (number of lines) to page \
through long files. Very long lines are cut. Binary files are refused, except that when media input is on pictures, PDFs, Word, \
PowerPoint, Excel and OpenDocument files, notebooks, audio and video are converted: give `pages` \
(\"3-5\": pages, slides, rows or cells) or `seconds` (\"30-90\") to read part of one; a CSV \
file is read as a table only with `pages`. Paths are relative to the \
working directory or absolute. When a tool output was too long it was saved and the result names \
a handle: read it with {\"handle\": \"<handle>\", \"offset\": N}.";

/// Input of `read`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadInput {
    /// File to read (relative to the working directory, or absolute).
    #[serde(default, alias = "file_path")]
    pub path: Option<String>,
    /// Handle of a saved long output, instead of `path`.
    #[serde(default)]
    pub handle: Option<String>,
    /// First line to return, 1-based (default 1).
    #[serde(default)]
    pub offset: Option<u64>,
    /// Most lines to return (default from config).
    #[serde(default)]
    pub limit: Option<u64>,
    /// Pages, slides, rows or notebook cells of a media file, like "3" or "3-7".
    #[serde(default)]
    pub pages: Option<String>,
    /// Seconds of an audio or video file, like "30-90" or "1:30-2:00".
    #[serde(default)]
    pub seconds: Option<String>,
}

/// The `read` tool.
#[derive(Debug, Default)]
pub struct ReadTool {
    files: Arc<FileState>,
}

impl ReadTool {
    /// A `read` tool that records what it reads in `files`.
    pub fn new(files: Arc<FileState>) -> Self {
        Self { files }
    }
}

/// What a `read` call points at.
enum Source {
    File(PathBuf),
    Spill(String, PathBuf),
}

fn source(input: &ReadInput, ctx: &ToolContext) -> Result<Source, ToolError> {
    if let Some(handle) = input.handle.as_deref().map(str::trim) {
        let path = handle_path(ctx, handle)
            .ok_or_else(|| ToolError::InvalidInput(format!("read: invalid handle {handle:?}")))?;
        return Ok(Source::Spill(handle.to_owned(), path));
    }
    let Some(raw) = input.path.as_deref().filter(|p| !p.trim().is_empty()) else {
        return Err(ToolError::InvalidInput(
            "read: give `path` (a file) or `handle` (a saved output)".to_owned(),
        ));
    };
    let path = paths::resolve(raw, ctx);
    // A handle passed as `path`: accept it when no such file exists.
    if !path.exists()
        && let Some(spilled) = handle_path(ctx, raw.trim())
        && std::fs::symlink_metadata(&spilled).is_ok_and(|m| m.is_file())
    {
        return Ok(Source::Spill(raw.trim().to_owned(), spilled));
    }
    Ok(Source::File(path))
}

#[async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &'static str {
        "read"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        input::schema::<ReadInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: ReadInput = input::parse("read", input)?;
        Ok(match source(&input, ctx)? {
            Source::File(path) => PermissionTarget::Paths {
                paths: paths::targets(&path, ctx),
                access: PathAccess::Read,
            },
            // Saved outputs are the agent's own state.
            Source::Spill(..) => PermissionTarget::None,
        })
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let input: ReadInput = input::parse("read", &input)?;
        let source = source(&input, &ctx)?;
        if let (Source::File(path), Some(media)) = (&source, ctx.media.clone())
            && let Some(out) = self.read_media(path, &input, media.as_ref(), &ctx).await
        {
            return out;
        }
        let files = Arc::clone(&self.files);
        tokio::task::spawn_blocking(move || match source {
            Source::Spill(handle, path) => {
                // Never through a symlink: a handle reads the agent's own files only.
                let regular = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
                if !regular {
                    return Ok(model_error(format!(
                        "No saved output has the handle {handle:?}. Use the handle exactly as the \
                         earlier result gave it."
                    )));
                }
                read_window(&path, &format!("output {handle}"), &input, &ctx)
            }
            Source::File(path) => {
                let shown = paths::display(&path, &ctx);
                if let Some(err) = check_readable(&path, &shown) {
                    return Ok(err);
                }
                let out = read_window(&path, &shown, &input, &ctx)?;
                if !out.is_error {
                    files.record(&ctx.thread_id, &paths::real(&path, &ctx));
                }
                Ok(out)
            }
        })
        .await
        .map_err(|e| ToolError::Internal(format!("read task failed: {e}")))?
    }
}

impl ReadTool {
    /// A media file through the media hook; `None` when it is not one (read as text).
    async fn read_media(
        &self,
        path: &Path,
        input: &ReadInput,
        media: &dyn crate::media::MediaHook,
        ctx: &ToolContext,
    ) -> Option<Result<ToolOutput, ToolError>> {
        let shown = paths::display(path, ctx);
        if let Some(err) = check_readable(path, &shown) {
            return Some(Ok(err));
        }
        let ranged = input.pages.is_some() || input.seconds.is_some();
        let head = read_head(path).ok()?;
        if !media.converts(path, &head, ranged) {
            return None;
        }
        let mut range = crate::media::MediaRange::default();
        if let Some(pages) = &input.pages {
            match crate::media::parse_pages(pages) {
                Ok(p) => range.pages = Some(p),
                Err(e) => return Some(Ok(model_error(e))),
            }
        }
        if let Some(seconds) = &input.seconds {
            match crate::media::parse_seconds(seconds) {
                Ok(s) => range.seconds = Some(s),
                Err(e) => return Some(Ok(model_error(e))),
            }
        }
        Some(
            match media.convert_file(path, range, ctx.cancel.clone()).await {
                Ok(converted) => {
                    let out = crate::media::output(&format!("{shown}:"), converted, ctx);
                    if out.is_ok() {
                        self.files.record(&ctx.thread_id, &paths::real(path, ctx));
                    }
                    out
                }
                Err(crate::media::MediaFailure::Cancelled) => Err(ToolError::Cancelled),
                Err(crate::media::MediaFailure::Message(m)) => {
                    Ok(model_error(format!("Cannot read {shown}: {m}")))
                }
            },
        )
    }
}

/// The first bytes of a file, to tell its type.
fn read_head(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut head = Vec::with_capacity(64);
    std::fs::File::open(path)?.take(64).read_to_end(&mut head)?;
    Ok(head)
}

/// An error result when `path` is missing or a directory.
pub(crate) fn check_readable(path: &Path, shown: &str) -> Option<ToolOutput> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Some(model_error(format!(
            "{shown} is a directory, not a file. Use glob to list files in it."
        ))),
        // FIFOs, sockets and devices would block or never end.
        Ok(meta) if !meta.is_file() => Some(model_error(format!(
            "{shown} is not a regular file (a pipe, socket or device); the file tools read and \
             change regular files only."
        ))),
        Ok(_) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut msg = format!("File not found: {shown} (resolved to {}).", path.display());
            let similar = similar_names(path);
            if !similar.is_empty() {
                let _ = write!(msg, " Did you mean: {}?", similar.join(", "));
            }
            Some(model_error(msg))
        }
        Err(e) => Some(model_error(format!("Cannot read {shown}: {e}"))),
    }
}

/// Up to three names in the parent directory that differ from the file name only in case or
/// extension.
fn similar_names(path: &Path) -> Vec<String> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Vec::new();
    };
    let name = name.to_string_lossy().to_lowercase();
    let stem = name.split('.').next().unwrap_or(&name).to_owned();
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let lower = n.to_lowercase();
            lower == name || lower.split('.').next() == Some(stem.as_str())
        })
        .collect();
    found.sort();
    found.truncate(3);
    found
}

/// `true` when the first bytes of `path` hold a NUL byte.
pub(crate) fn is_binary(path: &Path) -> std::io::Result<bool> {
    let mut buf = vec![0u8; BINARY_SNIFF_BYTES];
    let mut file = std::fs::File::open(path)?;
    let mut filled = 0;
    while filled < buf.len() {
        let n = file.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(buf[..filled].contains(&0))
}

/// Cuts `line` to `max` characters, saying how many were left out.
fn cut_line(line: &str, max: usize) -> String {
    match line.char_indices().nth(max) {
        None => line.to_owned(),
        Some((idx, _)) => {
            let rest = line[idx..].chars().count();
            format!("{}… [{rest} more characters]", &line[..idx])
        }
    }
}

/// Reads one line (up to and including `\n`) into `buf`, keeping at most `cap` bytes and
/// skipping the rest, so one huge line (a minified file) never fills memory. Returns the
/// bytes consumed, how many of them were skipped, and the line's length in bytes (without its `\n`) and how many of them were skipped.
fn read_line_capped(
    reader: &mut impl BufRead,
    buf: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<(usize, usize, usize)> {
    let mut total = 0;
    let mut dropped = 0;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok((total, dropped, total));
        }
        let (part, done) = match chunk.iter().position(|&b| b == b'\n') {
            Some(i) => (&chunk[..=i], true),
            None => (chunk, false),
        };
        let len = part.len();
        let room = cap.saturating_sub(buf.len());
        let keep = len.min(room);
        buf.extend_from_slice(&part[..keep]);
        dropped += len - keep;
        total += len;
        reader.consume(len);
        if done {
            return Ok((total, dropped, total - 1));
        }
    }
}

fn read_window(
    path: &Path,
    shown: &str,
    input: &ReadInput,
    ctx: &ToolContext,
) -> Result<ToolOutput, ToolError> {
    let io_err = |e: std::io::Error| Ok(model_error(format!("Cannot read {shown}: {e}")));
    match is_binary(path) {
        Ok(true) => {
            let len = std::fs::metadata(path).map_or(0, |m| m.len());
            return Ok(model_error(format!(
                "{shown} is a binary file ({len} bytes); read shows text files only."
            )));
        }
        Ok(false) => {}
        Err(e) => return io_err(e),
    }
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return io_err(e),
    };
    let cfg = &ctx.config;
    let offset = input.offset.unwrap_or(1).max(1);
    let limit = input.limit.unwrap_or(cfg.read_default_lines).max(1);
    let max_chars = usize::try_from(cfg.read_max_line_chars).unwrap_or(usize::MAX);
    let max_bytes = usize::try_from(cfg.max_output_bytes).unwrap_or(usize::MAX);

    let mut reader = BufReader::new(file);
    // Bytes of one line kept in memory: enough for `max_chars` characters of any UTF-8.
    let line_cap = max_chars.saturating_mul(4).saturating_add(8);
    let mut raw = Vec::new();
    let mut out = String::new();
    let mut line_no: u64 = 0;
    let mut last_shown: u64 = 0;
    let mut budget_hit = false;
    loop {
        raw.clear();
        let (n, dropped, line_len) = match read_line_capped(&mut reader, &mut raw, line_cap) {
            Ok(v) => v,
            Err(e) => return io_err(e),
        };
        if n == 0 {
            break;
        }
        line_no += 1;
        if line_no < offset || line_no >= offset.saturating_add(limit) || budget_hit {
            continue;
        }
        let mut text = String::from_utf8_lossy(&raw).into_owned();
        if text.ends_with('\n') {
            text.pop();
        }
        if text.ends_with('\r') {
            text.pop();
        }
        let shown_line = if dropped == 0 {
            cut_line(&text, max_chars)
        } else {
            let end = text
                .char_indices()
                .nth(max_chars)
                .map_or(text.len(), |(i, _)| i);
            let more = line_len - end;
            format!("{}… [{more} more bytes]", &text[..end])
        };
        let entry = format!("{line_no:>6}\t{shown_line}\n");
        if !out.is_empty() && out.len() + entry.len() > max_bytes {
            budget_hit = true;
            continue;
        }
        out.push_str(&entry);
        last_shown = line_no;
    }
    let total = line_no;
    if total == 0 {
        return Ok(ok(format!("[{shown} is empty]")));
    }
    if offset > total {
        return Ok(model_error(format!(
            "offset {offset} is past the end of {shown}, which has {total} lines."
        )));
    }
    if offset > 1 || last_shown < total {
        let _ = write!(out, "\n[{shown}: lines {offset}-{last_shown} of {total}");
        if last_shown < total {
            let _ = write!(out, "; continue with offset {}", last_shown + 1);
        }
        out.push(']');
    }
    Ok(ok(out))
}
