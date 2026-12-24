//! `edit`: replace an exact string in a file. The match must be unique unless `replace_all`.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::ApprovalDetail;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::output::{lines, model_error, ok};
use crate::read::{check_readable, is_binary};
use crate::state::FileState;
use crate::write::{changed_error, replace_file, unified_diff};
use crate::{
    PathAccess, PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input, paths,
};

const DESCRIPTION: &str = "Replace exact text in a file. `old_string` must match the file \
exactly, including indentation (tabs or spaces) and line breaks, and must occur exactly once \
unless `replace_all` is true; include a few surrounding lines to make it unique. Do not include \
the line-number prefixes that read shows. Read the file first. An empty `old_string` creates a \
new file (or fills an empty one) with `new_string`.";

/// Most lines of the changed region shown after an edit.
const SNIPPET_LINES: usize = 20;

/// Input of `edit`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct EditInput {
    /// File to change (relative to the working directory, or absolute).
    #[serde(alias = "file_path")]
    pub path: String,
    /// Exact text to replace.
    pub old_string: String,
    /// Text to put in its place.
    pub new_string: String,
    /// Replace every occurrence instead of requiring exactly one (default false).
    #[serde(default)]
    pub replace_all: bool,
}

/// The `edit` tool.
#[derive(Debug, Default)]
pub struct EditTool {
    files: Arc<FileState>,
}

impl EditTool {
    /// An `edit` tool sharing what was read with `files`.
    pub fn new(files: Arc<FileState>) -> Self {
        Self { files }
    }
}

/// A computed edit: the new content and what to tell the model.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Applied {
    /// New file content.
    pub content: String,
    /// Occurrences replaced.
    pub count: usize,
    /// Byte offset of the first replacement in `content`.
    pub first_at: usize,
    /// Length of the inserted text (after line-ending adjustment).
    pub inserted_len: usize,
    /// `true` when the match needed CRLF line endings.
    pub crlf: bool,
}

/// 1-based line of byte offset `at` in `s`.
fn line_of(s: &str, at: usize) -> usize {
    s[..at].matches('\n').count() + 1
}

/// `true` when every non-empty line of `s` starts with a `read`-style line number and tab.
fn has_line_number_prefixes(s: &str) -> bool {
    let mut any = false;
    for line in s.lines().filter(|l| !l.trim().is_empty()) {
        let t = line.trim_start();
        let digits = t.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || !t[digits..].starts_with('\t') {
            return false;
        }
        any = true;
    }
    any
}

/// First line (1-based) where `old`'s lines match `content`'s with surrounding whitespace
/// ignored.
fn loose_match(content: &str, old: &str) -> Option<usize> {
    let want: Vec<&str> = old.lines().map(str::trim).collect();
    if want.iter().all(|l| l.is_empty()) {
        return None;
    }
    let have: Vec<&str> = content.lines().map(str::trim).collect();
    if want.len() > have.len() {
        return None;
    }
    (0..=have.len() - want.len())
        .find(|&i| have[i..i + want.len()] == want[..])
        .map(|i| i + 1)
}

/// Applies the replacement, or returns a message the model can act on.
pub(crate) fn apply(
    content: &str,
    old: &str,
    new: &str,
    replace_all: bool,
    shown: &str,
) -> Result<Applied, String> {
    if old == new {
        return Err("old_string and new_string are identical; there is nothing to change.".into());
    }
    let mut old_s = old.to_owned();
    let mut new_s = new.to_owned();
    let mut count = content.matches(old_s.as_str()).count();
    let mut crlf = false;
    if count == 0 && content.contains("\r\n") && old.contains('\n') && !old.contains("\r\n") {
        // The model saw lines without their `\r`: match and insert with CRLF endings.
        old_s = old.replace('\n', "\r\n");
        new_s = new.replace("\r\n", "\n").replace('\n', "\r\n");
        count = content.matches(old_s.as_str()).count();
        crlf = count > 0;
    }
    if count == 0 {
        let mut msg = format!("old_string was not found in {shown}.");
        if has_line_number_prefixes(old) {
            msg.push_str(
                " It starts its lines with line numbers and a tab as read shows them; those are \
                 not part of the file. Leave them out.",
            );
        } else if let Some(line) = loose_match(content, old) {
            let end = line + old.lines().count().saturating_sub(1);
            let _ = write!(
                msg,
                " Lines {line}-{end} match when indentation and trailing spaces are ignored, so \
                 the whitespace differs (tabs vs spaces?). Read those lines and copy them exactly."
            );
        } else {
            msg.push_str(
                " Read the file again and copy the text exactly, including whitespace and line \
                 breaks.",
            );
        }
        return Err(msg);
    }
    if count > 1 && !replace_all {
        let lines: Vec<String> = content
            .match_indices(old_s.as_str())
            .take(10)
            .map(|(at, _)| line_of(content, at).to_string())
            .collect();
        return Err(format!(
            "old_string occurs {count} times in {shown} (at lines {}{}). Include more \
             surrounding lines so it matches exactly once, or set replace_all to true to change \
             every occurrence.",
            lines.join(", "),
            if count > 10 { ", ..." } else { "" }
        ));
    }
    let first_at = content.find(old_s.as_str()).unwrap_or(0);
    // `matches` counts non-overlapping occurrences: "aa" in "aaa" is one, yet it could mean
    // either place.
    if count == 1 && !replace_all {
        let next = content[first_at..]
            .char_indices()
            .nth(1)
            .map_or(content.len(), |(i, _)| first_at + i);
        if content[next..].contains(old_s.as_str()) {
            return Err(format!(
                "old_string matches {shown} in overlapping places (line {}). Include more \
                 surrounding text so it matches exactly one place.",
                line_of(content, first_at)
            ));
        }
    }
    let content = if replace_all {
        content.replace(old_s.as_str(), &new_s)
    } else {
        content.replacen(old_s.as_str(), &new_s, 1)
    };
    Ok(Applied {
        content,
        count,
        first_at,
        inserted_len: new_s.len(),
        crlf,
    })
}

/// Numbered lines around the first change, so the model sees the result.
fn snippet(applied: &Applied) -> String {
    let start_line = line_of(&applied.content, applied.first_at);
    let end_line = line_of(&applied.content, applied.first_at + applied.inserted_len);
    let from = start_line.saturating_sub(2).max(1);
    let to = (end_line + 2).min(from + SNIPPET_LINES - 1);
    let mut out = String::new();
    for (i, line) in applied.content.lines().enumerate() {
        let n = i + 1;
        if n < from {
            continue;
        }
        if n > to {
            break;
        }
        let _ = writeln!(out, "{n:>6}\t{}", line.trim_end_matches('\r'));
    }
    out
}

/// What an edit call resolves to before anything is written.
enum Plan {
    /// Write `content` to the file (new or changed) and answer `message`.
    Write { content: String, message: String },
    /// Answer with this error.
    Fail(ToolOutput),
}

fn plan(path: &Path, shown: &str, input: &EditInput, files: &FileState, ctx: &ToolContext) -> Plan {
    let shown = shown.to_owned();
    let exists = path.exists();
    if !exists {
        if input.old_string.is_empty() {
            let n = lines(input.new_string.lines().count());
            return Plan::Write {
                content: input.new_string.clone(),
                message: format!("Created {shown} ({n})."),
            };
        }
        if let Some(mut err) = check_readable(path, &shown) {
            err.content
                .push_str(" To create a new file use write, or edit with an empty old_string.");
            return Plan::Fail(err);
        }
    }
    if let Some(err) = check_readable(path, &shown) {
        return Plan::Fail(err);
    }
    match is_binary(path) {
        Ok(true) => {
            return Plan::Fail(model_error(format!(
                "{shown} is a binary file; edit changes text files only."
            )));
        }
        Ok(false) => {}
        Err(e) => return Plan::Fail(model_error(format!("Cannot read {shown}: {e}"))),
    }
    if let Some(err) = changed_error(files, path, &shown, ctx) {
        return Plan::Fail(err);
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return Plan::Fail(model_error(format!("Cannot read {shown}: {e}"))),
    };
    let Ok(content) = String::from_utf8(bytes) else {
        return Plan::Fail(model_error(format!(
            "{shown} is not valid UTF-8; edit changes UTF-8 text only. Use write to replace it."
        )));
    };
    if input.old_string.is_empty() {
        if content.is_empty() {
            let n = lines(input.new_string.lines().count());
            return Plan::Write {
                content: input.new_string.clone(),
                message: format!("Filled the empty file {shown} ({n})."),
            };
        }
        return Plan::Fail(model_error(format!(
            "old_string is empty but {shown} is not. Give the exact text to replace, or use \
             write to replace the whole file."
        )));
    }
    match apply(
        &content,
        &input.old_string,
        &input.new_string,
        input.replace_all,
        &shown,
    ) {
        Err(msg) => Plan::Fail(model_error(msg)),
        Ok(applied) => {
            let mut message = format!(
                "Edited {shown}: replaced {} occurrence{}{}.\n",
                applied.count,
                if applied.count == 1 { "" } else { "s" },
                if applied.crlf {
                    " (matched with the file's CRLF line endings)"
                } else {
                    ""
                }
            );
            message.push_str(&snippet(&applied));
            Plan::Write {
                content: applied.content,
                message,
            }
        }
    }
}

fn run_blocking(
    given: &Path,
    input: &EditInput,
    files: &FileState,
    ctx: &ToolContext,
) -> ToolOutput {
    // Through symlinks: the link stays, its target is replaced.
    let path = paths::real(given, ctx);
    let shown = paths::display(given, ctx);
    match plan(&path, &shown, input, files, ctx) {
        Plan::Fail(err) => err,
        Plan::Write { content, message } => {
            if let Some(parent) = path.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                return model_error(format!("Cannot create the directory for {shown}: {e}"));
            }
            if let Err(e) = replace_file(&path, content.as_bytes()) {
                return model_error(format!("Cannot write {shown}: {e}"));
            }
            files.record(&ctx.thread_id, &path);
            ok(message)
        }
    }
}

#[async_trait]
impl Tool for EditTool {
    fn name(&self) -> &'static str {
        "edit"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        input::schema::<EditInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Edit
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: EditInput = input::parse("edit", input)?;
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
        let input: EditInput = input::parse("edit", input)?;
        let path = paths::resolve(&input.path, ctx);
        let files = Arc::clone(&self.files);
        let ctx = ctx.clone();
        tokio::task::spawn_blocking(move || {
            let shown = paths::display(&path, &ctx);
            let path = paths::real(&path, &ctx);
            match plan(&path, &shown, &input, &files, &ctx) {
                Plan::Fail(_) => None,
                Plan::Write { content, .. } => {
                    let old = std::fs::read(&path).unwrap_or_default();
                    let diff = unified_diff(&shown, &String::from_utf8_lossy(&old), &content);
                    Some(ApprovalDetail::FileChange { path, diff })
                }
            }
        })
        .await
        .map_err(|e| ToolError::Internal(format!("edit preview failed: {e}")))
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let input: EditInput = input::parse("edit", &input)?;
        let path = paths::resolve(&input.path, &ctx);
        let files = Arc::clone(&self.files);
        tokio::task::spawn_blocking(move || run_blocking(&path, &input, &files, &ctx))
            .await
            .map_err(|e| ToolError::Internal(format!("edit task failed: {e}")))
    }
}
