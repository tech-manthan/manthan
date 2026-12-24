//! `write`: create or overwrite a whole file.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::ApprovalDetail;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::output::{lines, model_error, ok};
use crate::state::FileState;
use crate::{
    PathAccess, PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input, paths,
};

const DESCRIPTION: &str = "Write a whole file: creates it (and missing parent directories) or \
replaces all of its content. Prefer edit to change part of an existing file. Read an existing \
file before overwriting it.";

/// Input of `write`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct WriteInput {
    /// File to write (relative to the working directory, or absolute).
    #[serde(alias = "file_path")]
    pub path: String,
    /// The complete new content.
    pub content: String,
}

/// The `write` tool.
#[derive(Debug, Default)]
pub struct WriteTool {
    files: Arc<FileState>,
}

impl WriteTool {
    /// A `write` tool sharing what was read with `files`.
    pub fn new(files: Arc<FileState>) -> Self {
        Self { files }
    }
}

/// Unified diff of `old` to `new` for `shown`, as approval prompts show it.
pub(crate) fn unified_diff(shown: &str, old: &str, new: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{shown}"), &format!("b/{shown}"))
        .to_string()
}

/// The error for a file that changed since this thread read it, when the check is on.
pub(crate) fn changed_error(
    files: &FileState,
    path: &Path,
    shown: &str,
    ctx: &ToolContext,
) -> Option<ToolOutput> {
    (ctx.config.check_file_changed && files.changed_since_seen(&ctx.thread_id, path)).then(|| {
        model_error(format!(
            "{shown} changed on disk since you last read it (a command, the user or another \
             program changed it). Read it again, then retry with its current content."
        ))
    })
}

/// Replaces the file at `path` (a real path: no symlink in it) with `bytes` atomically: the
/// content goes to a new file in the same directory, which then takes the old one's place, so
/// a reader never sees a half-written file and a failed write leaves the old one as it was.
/// An existing file keeps its permission bits; a new one gets the usual mode (umask applies).
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let old = std::fs::metadata(path).ok();
    let mut attempt = 0u32;
    let (tmp, mut file) = loop {
        let tmp = dir.join(format!(
            ".{name}.manthan-{}-{attempt}.tmp",
            std::process::id()
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o666);
        }
        match options.open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 100 => {
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        file.write_all(bytes)?;
        if let Some(old) = &old {
            file.set_permissions(old.permissions())?;
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn line_count(s: &str) -> usize {
    s.lines().count()
}

#[async_trait]
impl Tool for WriteTool {
    fn name(&self) -> &'static str {
        "write"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        input::schema::<WriteInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Edit
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: WriteInput = input::parse("write", input)?;
        Ok(PermissionTarget::Paths {
            paths: paths::targets(&paths::resolve(&input.path, ctx), ctx),
            access: PathAccess::Write,
        })
    }

    async fn preview(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<Option<ApprovalDetail>, ToolError> {
        let input: WriteInput = input::parse("write", input)?;
        let path = paths::resolve(&input.path, ctx);
        let shown = paths::display(&path, ctx);
        // Only a regular file is read: a FIFO would block the preview.
        let regular = tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_file());
        let old = if regular {
            tokio::fs::read(&path).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        let old = String::from_utf8_lossy(&old);
        Ok(Some(ApprovalDetail::FileChange {
            diff: unified_diff(&shown, &old, &input.content),
            path,
        }))
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let input: WriteInput = input::parse("write", &input)?;
        let given = paths::resolve(&input.path, &ctx);
        let files = Arc::clone(&self.files);
        tokio::task::spawn_blocking(move || {
            let shown = paths::display(&given, &ctx);
            // Through symlinks: the link stays, its target is replaced.
            let path = paths::real(&given, &ctx);
            let old = match std::fs::metadata(&path) {
                Ok(meta) if meta.is_dir() => {
                    return model_error(format!("{shown} is a directory; give a file path."));
                }
                Ok(meta) if !meta.is_file() => {
                    return model_error(format!(
                        "{shown} is not a regular file (a pipe, socket or device); write \
                         replaces regular files only."
                    ));
                }
                Ok(_) => {
                    if let Some(err) = changed_error(&files, &path, &shown, &ctx) {
                        return err;
                    }
                    Some(std::fs::read(&path).unwrap_or_default())
                }
                Err(_) => None,
            };
            if let Some(parent) = path.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                return model_error(format!("Cannot create the directory for {shown}: {e}"));
            }
            if let Err(e) = replace_file(&path, input.content.as_bytes()) {
                return model_error(format!("Cannot write {shown}: {e}"));
            }
            files.record(&ctx.thread_id, &path);
            let n = lines(line_count(&input.content));
            let bytes = input.content.len();
            ok(match old {
                None => format!("Created {shown} ({n}, {bytes} bytes)."),
                Some(old) => format!(
                    "Overwrote {shown} ({n}, {bytes} bytes; it had {}).",
                    lines(line_count(&String::from_utf8_lossy(&old)))
                ),
            })
        })
        .await
        .map_err(|e| ToolError::Internal(format!("write task failed: {e}")))
    }
}
