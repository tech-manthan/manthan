//! `glob`: list files matching a pattern, honouring `.gitignore`.

use std::fmt::Write as _;
use std::path::PathBuf;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::output::{finish, model_error, ok};
use crate::{
    PathAccess, PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input, paths,
    sensitive,
};

const DESCRIPTION: &str = "Find files by name pattern, e.g. `**/*.rs` or `src/**/test_*.py`. A \
pattern without `/` matches file names at any depth (`*.toml`). Files ignored by .gitignore and \
hidden files are skipped. `path` is the directory to search (default: the working directory). \
Results are sorted by path.";

/// Input of `glob`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GlobInput {
    /// Glob pattern (`*`, `?`, `**`, `[abc]`, `{a,b}`).
    pub pattern: String,
    /// Directory to search (default: the working directory).
    #[serde(default)]
    pub path: Option<String>,
}

/// The `glob` tool.
#[derive(Debug, Default)]
pub struct GlobTool;

/// The search root of a `glob` or `grep` call.
pub(crate) fn search_root(path: Option<&str>, ctx: &ToolContext) -> PathBuf {
    match path.filter(|p| !p.trim().is_empty()) {
        Some(p) => paths::resolve(p, ctx),
        None => paths::normalize(&ctx.cwd),
    }
}

/// A walker over `root` honouring ignore files, sorted by name. With `sensitive`, entries
/// that look like secrets are skipped (the root itself is not: the permission engine checked
/// it by name).
pub(crate) fn walker(
    root: &std::path::Path,
    sensitive: Option<&sensitive::Filter>,
) -> ignore::Walk {
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .hidden(true)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .sort_by_file_name(std::cmp::Ord::cmp);
    if let Some(filter) = sensitive.cloned() {
        builder.filter_entry(move |entry| entry.depth() == 0 || !filter.skip(entry.path()));
    }
    builder.build()
}

/// The sensitive-file filter for a search, when `tools.search_skip_sensitive` is on.
pub(crate) fn sensitive_filter(ctx: &ToolContext) -> Option<sensitive::Filter> {
    ctx.config
        .search_skip_sensitive
        .then(sensitive::Filter::new)
}

fn run_blocking(input: &GlobInput, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
    let root = search_root(input.path.as_deref(), ctx);
    let shown_root = paths::display_dir(&root, ctx);
    if !root.is_dir() {
        return Ok(model_error(format!(
            "{shown_root} is not a directory (resolved to {}).",
            root.display()
        )));
    }
    let pattern = input.pattern.trim().trim_start_matches("./");
    let anchored = pattern.contains('/');
    let glob = match globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
    {
        Ok(g) => g.compile_matcher(),
        Err(e) => {
            return Ok(model_error(format!(
                "Invalid glob pattern {pattern:?}: {e}"
            )));
        }
    };
    let max = usize::try_from(ctx.config.max_results).unwrap_or(usize::MAX);
    let mut found = Vec::new();
    let mut more = 0usize;
    let filter = sensitive_filter(ctx);
    for entry in walker(&root, filter.as_ref()) {
        if ctx.cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&root) else {
            continue;
        };
        let hit = if anchored {
            glob.is_match(rel)
        } else {
            rel.file_name().is_some_and(|n| glob.is_match(n))
        };
        if hit {
            if found.len() < max {
                found.push(paths::display(entry.path(), ctx));
            } else {
                more += 1;
            }
        }
    }
    let skipped = filter.as_ref().map_or(0, sensitive::Filter::skipped);
    if found.is_empty() {
        let mut msg = format!("No files under {shown_root} match {pattern:?}.");
        if skipped > 0 {
            msg.push(' ');
            msg.push_str(&sensitive::note(skipped));
        }
        return Ok(ok(msg));
    }
    let mut out = found.join("\n");
    out.push('\n');
    if skipped > 0 {
        out.push_str(&sensitive::note(skipped));
        out.push('\n');
    }
    if more > 0 {
        let _ = write!(
            out,
            "[{more} more files match; showing the first {max}. Use a narrower pattern or path.]"
        );
    }
    finish(out, false, ctx)
}

#[async_trait]
impl Tool for GlobTool {
    fn name(&self) -> &'static str {
        "glob"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        input::schema::<GlobInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: GlobInput = input::parse("glob", input)?;
        Ok(PermissionTarget::Paths {
            paths: paths::targets(&search_root(input.path.as_deref(), ctx), ctx),
            access: PathAccess::Read,
        })
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let input: GlobInput = input::parse("glob", &input)?;
        tokio::task::spawn_blocking(move || run_blocking(&input, &ctx))
            .await
            .map_err(|e| ToolError::Internal(format!("glob task failed: {e}")))?
    }
}
