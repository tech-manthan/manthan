//! `write`: create or overwrite a whole file.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::ApprovalDetail;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::output::{model_error, ok};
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
            paths: vec![paths::resolve(&input.path, ctx)],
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
        let old = tokio::fs::read(&path).await.unwrap_or_default();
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
        let path = paths::resolve(&input.path, &ctx);
        let files = Arc::clone(&self.files);
        tokio::task::spawn_blocking(move || {
            let shown = paths::display(&path, &ctx);
            let old = match std::fs::metadata(&path) {
                Ok(meta) if meta.is_dir() => {
                    return model_error(format!("{shown} is a directory; give a file path."));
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
            if let Err(e) = std::fs::write(&path, input.content.as_bytes()) {
                return model_error(format!("Cannot write {shown}: {e}"));
            }
            files.record(&ctx.thread_id, &path);
            let lines = line_count(&input.content);
            let bytes = input.content.len();
            ok(match old {
                None => format!("Created {shown} ({lines} lines, {bytes} bytes)."),
                Some(old) => format!(
                    "Overwrote {shown} ({lines} lines, {bytes} bytes; it had {} lines).",
                    line_count(&String::from_utf8_lossy(&old))
                ),
            })
        })
        .await
        .map_err(|e| ToolError::Internal(format!("write task failed: {e}")))
    }
}
