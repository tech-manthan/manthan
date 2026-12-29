//! Output discipline: a result above `tools.max_output_bytes` is saved under
//! [`ToolContext::spill_dir`] and the model gets the first `head_lines` and last `tail_lines`
//! with "N lines omitted, read with handle X" between them. `read` accepts the handle.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use manthan_agent_protocol::{ToolOutput, Truncation};

use crate::{ToolContext, ToolError};

/// A successful answer for the model.
pub fn ok(content: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: content.into(),
        is_error: false,
        truncation: None,
        images: Vec::new(),
    }
}

/// An error the model can act on (`is_error: true`).
pub fn model_error(content: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: content.into(),
        is_error: true,
        truncation: None,
        images: Vec::new(),
    }
}

/// "1 line" / "N lines".
pub fn lines(n: usize) -> String {
    if n == 1 {
        "1 line".to_owned()
    } else {
        format!("{n} lines")
    }
}

/// `true` when `handle` has the shape of a spill handle (letters, digits, `_`, `-`, `.`, no
/// path separators, not hidden).
pub fn is_valid_handle(handle: &str) -> bool {
    !handle.is_empty()
        && handle.len() <= 128
        && !handle.starts_with('.')
        && handle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// The file a spill handle names.
pub fn handle_path(ctx: &ToolContext, handle: &str) -> Option<PathBuf> {
    is_valid_handle(handle).then(|| ctx.spill_dir.join(format!("{handle}.txt")))
}

/// Returns `content` as it is when it fits `max_output_bytes`; otherwise saves it under the
/// spill directory and returns head + tail + the omission note, with `truncation` set.
pub fn finish(content: String, is_error: bool, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
    let max = usize::try_from(ctx.config.max_output_bytes).unwrap_or(usize::MAX);
    if content.len() <= max {
        return Ok(ToolOutput {
            content,
            is_error,
            truncation: None,
            images: Vec::new(),
        });
    }
    let handle = spill(&content, ctx)?;
    let (shown, truncation) = summarize(&content, &handle, ctx);
    Ok(ToolOutput {
        content: shown,
        is_error,
        truncation: Some(truncation),
        images: Vec::new(),
    })
}

/// Head + tail view of `content` with the omission note.
fn summarize(content: &str, handle: &str, ctx: &ToolContext) -> (String, Truncation) {
    let max = usize::try_from(ctx.config.max_output_bytes).unwrap_or(usize::MAX);
    let head_n = usize::try_from(ctx.config.head_lines).unwrap_or(usize::MAX);
    let tail_n = usize::try_from(ctx.config.tail_lines).unwrap_or(usize::MAX);
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let (head, tail, omitted) = if total > head_n.saturating_add(tail_n) {
        (
            lines[..head_n].join("\n"),
            lines[total - tail_n..].join("\n"),
            total - head_n - tail_n,
        )
    } else {
        // Few but very long lines: split by lines in half, then cut by bytes below.
        let half = total / 2;
        (lines[..half].join("\n"), lines[half..].join("\n"), 0)
    };
    // Each side gets at most half the budget, cut on a char boundary.
    let budget = (max / 2).max(1);
    let head = cut_end(&head, budget);
    let tail = cut_start(&tail, budget);
    let first_omitted = head_n.min(total) + 1;
    let note = format!(
        "[{omitted} lines omitted ({total} lines, {bytes} bytes in all), read with handle {handle}: \
         read {{\"handle\": \"{handle}\", \"offset\": {first_omitted}}}]",
        bytes = content.len(),
    );
    let shown = format!("{head}\n\n{note}\n\n{tail}");
    (
        shown,
        Truncation {
            handle: handle.to_owned(),
            total_lines: total as u64,
            omitted_lines: omitted as u64,
            total_bytes: content.len() as u64,
        },
    )
}

/// At most `max` bytes from the start of `s`, with a marker when cut.
fn cut_end(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… [{} bytes cut]", &s[..end], s.len() - end)
}

/// At most `max` bytes from the end of `s`, with a marker when cut.
fn cut_start(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!("[{} bytes cut] …{}", start, &s[start..])
}

/// Writes `content` to a new file in the spill directory and returns its handle.
fn spill(content: &str, ctx: &ToolContext) -> Result<String, ToolError> {
    create_private_dir(&ctx.spill_dir)
        .map_err(|e| ToolError::Internal(format!("cannot create the spill directory: {e}")))?;
    let base: String = ctx
        .call_id
        .0
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let base = if base.is_empty() || base.starts_with('-') {
        format!("out{base}")
    } else {
        base
    };
    // Some models repeat call ids across turns: never overwrite an older spill.
    for n in 1u32..10_000 {
        let handle = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        let path = ctx.spill_dir.join(format!("{handle}.txt"));
        match open_new_private(&path) {
            Ok(mut file) => {
                file.write_all(content.as_bytes())
                    .map_err(|e| ToolError::Internal(format!("cannot save output: {e}")))?;
                return Ok(handle);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(ToolError::Internal(format!("cannot save output: {e}"))),
        }
    }
    Err(ToolError::Internal(
        "cannot save output: too many spill files for this call id".to_owned(),
    ))
}

/// Creates `dir` (and parents), owner-only on Unix.
pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Opens a new file that must not exist yet, owner-only on Unix.
pub(crate) fn open_new_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ToolsConfig;
    use crate::testing::context;

    fn small_ctx(dir: &Path) -> ToolContext {
        let mut ctx = context(dir.to_path_buf());
        ctx.config = Arc::new(ToolsConfig {
            max_output_bytes: 200,
            head_lines: 3,
            tail_lines: 2,
            ..ToolsConfig::default()
        });
        ctx
    }

    #[test]
    fn small_output_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = small_ctx(dir.path());
        let out = finish("hello\n".to_owned(), false, &ctx).unwrap();
        assert_eq!(out.content, "hello\n");
        assert!(out.truncation.is_none());
        assert!(!ctx.spill_dir.exists());
    }

    #[test]
    fn large_output_spills_with_head_tail_and_handle() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = small_ctx(dir.path());
        let content = (1..=100)
            .map(|i| format!("line {i}\n"))
            .collect::<Vec<_>>()
            .concat();
        let out = finish(content.clone(), false, &ctx).unwrap();
        let t = out.truncation.clone().unwrap();
        assert_eq!(t.handle, "call_test");
        assert_eq!(t.total_lines, 100);
        assert_eq!(t.omitted_lines, 95);
        assert_eq!(t.total_bytes, content.len() as u64);
        pretty_assertions::assert_eq!(
            out.content,
            "line 1\nline 2\nline 3\n\n[95 lines omitted (100 lines, 792 bytes in all), read with \
             handle call_test: read {\"handle\": \"call_test\", \"offset\": 4}]\n\nline 99\nline 100"
        );
        let saved = std::fs::read_to_string(handle_path(&ctx, "call_test").unwrap()).unwrap();
        assert_eq!(saved, content);
        // A second spill with the same call id gets a new handle.
        let again = finish(content, false, &ctx).unwrap();
        assert_eq!(again.truncation.unwrap().handle, "call_test-2");
    }

    #[test]
    fn long_single_line_is_cut_by_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = small_ctx(dir.path());
        let content = "é".repeat(500);
        let out = finish(content, false, &ctx).unwrap();
        assert!(out.content.len() < 400, "{}", out.content.len());
        assert!(out.content.contains("bytes cut"));
    }

    #[test]
    fn handle_validation() {
        for good in ["call_1", "toolu_01AB-2", "a.b"] {
            assert!(is_valid_handle(good), "{good}");
        }
        for bad in ["", "../x", "a/b", ".hidden", "a\\b", "x y"] {
            assert!(!is_valid_handle(bad), "{bad}");
        }
    }
}
