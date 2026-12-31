//! `grep`: search file contents with ripgrep's libraries, honouring `.gitignore`.

use std::fmt::Write as _;
use std::path::Path;

use async_trait::async_trait;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkMatch};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::glob::{search_root, sensitive_filter, walker};
use crate::output::{finish, model_error, ok};
use crate::{
    PathAccess, PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input, paths,
    sensitive,
};

const DESCRIPTION: &str = "Search file contents with a regular expression (Rust regex syntax, like ripgrep). \
`path`: a file or directory (default: the working directory). `glob`: which files to \
search (`*.rs`, `src/**/*.ts`). `output_mode`: `content` (default; `path:line:text`), \
`files_with_matches` (paths only) or `count` (matches per file). Files ignored by \
.gitignore, hidden files and binary files are skipped. Example: {\"pattern\": \"fn \
main\", \"path\": \"src\", \"glob\": \"*.rs\"}.";

/// What `grep` returns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    /// Matching lines with path and line number.
    #[default]
    Content,
    /// Paths of files with at least one match.
    FilesWithMatches,
    /// Matching lines per file.
    Count,
}

/// Input of `grep`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GrepInput {
    /// Regular expression to search for.
    pub pattern: String,
    /// File or directory to search (default: the working directory).
    #[serde(default)]
    pub path: Option<String>,
    /// Only search files matching this glob.
    #[serde(default)]
    pub glob: Option<String>,
    /// Ignore case (default false).
    #[serde(default)]
    pub case_insensitive: bool,
    /// Treat `pattern` as literal text, not a regex (default false).
    #[serde(default)]
    pub literal: bool,
    /// Lines of context before and after each match (content mode, default 0).
    #[serde(default)]
    pub context: Option<u8>,
    /// What to return (default `content`).
    #[serde(default)]
    pub output_mode: OutputMode,
}

/// The `grep` tool.
#[derive(Debug, Default)]
pub struct GrepTool;

/// Collects the lines of one file.
struct Collect<'a> {
    shown: &'a str,
    max_chars: usize,
    /// Context lines are on, so gaps between groups get `--`.
    context: bool,
    lines: Vec<String>,
    matches: usize,
    last_line: Option<u64>,
}

impl Collect<'_> {
    fn push(&mut self, sep: char, line_number: Option<u64>, bytes: &[u8]) {
        let n = line_number.unwrap_or(0);
        if self.context
            && let Some(last) = self.last_line
            && n > last + 1
            && !self.lines.is_empty()
        {
            self.lines.push("--".to_owned());
        }
        self.last_line = Some(n);
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches(['\n', '\r']);
        let text = match text.char_indices().nth(self.max_chars) {
            Some((idx, _)) => format!("{}…", &text[..idx]),
            None => text.to_owned(),
        };
        self.lines.push(format!("{}:{n}{sep}{text}", self.shown));
    }
}

impl Sink for Collect<'_> {
    type Error = std::io::Error;

    fn matched(&mut self, _: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        self.matches += 1;
        // Match lines are `path:n:text`; context lines `path:n-text`.
        self.push(':', mat.line_number(), mat.bytes());
        Ok(true)
    }

    fn context(&mut self, _: &Searcher, ctx: &SinkContext<'_>) -> Result<bool, Self::Error> {
        self.push('-', ctx.line_number(), ctx.bytes());
        Ok(true)
    }
}

fn file_filter(glob: Option<&str>) -> Result<Option<(globset::GlobMatcher, bool)>, String> {
    let Some(pattern) = glob.map(str::trim).filter(|g| !g.is_empty()) else {
        return Ok(None);
    };
    let pattern = pattern.trim_start_matches("./");
    globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|g| Some((g.compile_matcher(), pattern.contains('/'))))
        .map_err(|e| format!("Invalid glob {pattern:?}: {e}"))
}

#[expect(
    clippy::too_many_lines,
    reason = "one linear pass: validate, walk, collect per output mode"
)]
fn run_blocking(input: &GrepInput, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
    let root = search_root(input.path.as_deref(), ctx);
    let shown_root = paths::display_dir(&root, ctx);
    if !root.exists() {
        return Ok(model_error(format!(
            "{shown_root} does not exist (resolved to {}).",
            root.display()
        )));
    }
    let matcher = match RegexMatcherBuilder::new()
        .case_insensitive(input.case_insensitive)
        .fixed_strings(input.literal)
        .build(&input.pattern)
    {
        Ok(m) => m,
        Err(e) => {
            return Ok(model_error(format!(
                "Invalid regex {:?}: {e}. Escape special characters or set literal to true.",
                input.pattern
            )));
        }
    };
    let filter = match file_filter(input.glob.as_deref()) {
        Ok(f) => f,
        Err(msg) => return Ok(model_error(msg)),
    };
    let context = usize::from(input.context.unwrap_or(0));
    let mut searcher = SearcherBuilder::new()
        .line_number(true)
        .binary_detection(BinaryDetection::quit(0))
        .before_context(context)
        .after_context(context)
        .build();
    let max = usize::try_from(ctx.config.max_results).unwrap_or(usize::MAX);
    let max_chars = usize::try_from(ctx.config.read_max_line_chars).unwrap_or(usize::MAX);
    let mut out: Vec<String> = Vec::new();
    let mut total_matches = 0usize;
    let mut files = 0usize;
    let mut capped = false;
    let search_dir = if root.is_dir() {
        root.clone()
    } else {
        root.parent()
            .map_or_else(|| root.clone(), Path::to_path_buf)
    };
    let sensitive = sensitive_filter(ctx);
    for entry in walker(&root, sensitive.as_ref()) {
        if ctx.cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        if let Some((glob, anchored)) = &filter {
            let rel = entry
                .path()
                .strip_prefix(&search_dir)
                .unwrap_or(entry.path());
            let hit = if *anchored {
                glob.is_match(rel)
            } else {
                rel.file_name().is_some_and(|n| glob.is_match(n))
            };
            if !hit {
                continue;
            }
        }
        let shown = paths::display(entry.path(), ctx);
        let mut sink = Collect {
            shown: &shown,
            max_chars,
            context: context > 0,
            lines: Vec::new(),
            matches: 0,
            last_line: None,
        };
        if searcher
            .search_path(&matcher, entry.path(), &mut sink)
            .is_err()
        {
            continue;
        }
        if sink.matches == 0 {
            continue;
        }
        files += 1;
        total_matches += sink.matches;
        if capped {
            continue;
        }
        match input.output_mode {
            OutputMode::Content => {
                if !out.is_empty() && context > 0 {
                    out.push("--".to_owned());
                }
                for line in sink.lines {
                    if out.len() >= max {
                        capped = true;
                        break;
                    }
                    out.push(line);
                }
            }
            OutputMode::FilesWithMatches => {
                if out.len() >= max {
                    capped = true;
                } else {
                    out.push(shown);
                }
            }
            OutputMode::Count => {
                if out.len() >= max {
                    capped = true;
                } else {
                    out.push(format!("{shown}:{}", sink.matches));
                }
            }
        }
    }
    let skipped = sensitive.as_ref().map_or(0, sensitive::Filter::skipped);
    if files == 0 {
        let mut msg = format!("No matches for {:?} under {shown_root}.", input.pattern);
        if skipped > 0 {
            msg.push(' ');
            msg.push_str(&sensitive::note(skipped));
        }
        return Ok(ok(msg));
    }
    let mut text = out.join("\n");
    text.push('\n');
    if skipped > 0 {
        text.push_str(&sensitive::note(skipped));
        text.push('\n');
    }
    if capped {
        let _ = write!(
            text,
            "[Stopped at {max} result lines; {total_matches} matching lines in {files} files in \
             all. Narrow the pattern, path or glob.]"
        );
    }
    finish(text, false, ctx)
}

#[async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &'static str {
        "grep"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        input::schema::<GrepInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: GrepInput = input::parse("grep", input)?;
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
        let input: GrepInput = input::parse("grep", &input)?;
        tokio::task::spawn_blocking(move || run_blocking(&input, &ctx))
            .await
            .map_err(|e| ToolError::Internal(format!("grep task failed: {e}")))?
    }
}
