//! Language server tools: `lsp` (diagnostics, definition, references; read-only) and
//! `lsp_rename` (a rename across the project, written as an edit whose diff the user approves).
//!
//! Servers come from `[tools] lsp_servers`, one per language, chosen by file extension. Each
//! starts on first use in the project root and stays up for the session.

pub mod client;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::ApprovalDetail;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

pub use client::{LspClient, LspError, file_uri, uri_path};

use crate::output::{finish, model_error, ok};
use crate::state::FileState;
use crate::write::{replace_file, unified_diff};
use crate::{
    PathAccess, PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input, paths,
};

const LSP_DESCRIPTION: &str = "Ask the project's language server about code. operation \
`diagnostics` lists errors and warnings in a file; `definition` finds where the symbol at \
line/column is defined; `references` lists every use of it. Lines and columns start at 1. \
Prefer this to grep for finding definitions and uses of a symbol.";

const RENAME_DESCRIPTION: &str = "Rename the symbol at line/column (1-based) everywhere in the \
project through the language server: every reference, in every file, is changed in one edit. \
Safer than editing each use by hand.";

/// Most locations listed in one answer.
const MAX_LOCATIONS: usize = 200;

/// Running servers, by language name and project root. Shared by `lsp` and `lsp_rename`.
#[derive(Default)]
pub struct LspSessions {
    clients: tokio::sync::Mutex<HashMap<(String, PathBuf), Arc<LspClient>>>,
}

impl LspSessions {
    async fn client(
        &self,
        path: &Path,
        ctx: &ToolContext,
    ) -> Result<(Arc<LspClient>, String), String> {
        let Some((language, server)) = ctx.config.lsp_server_for(path) else {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Err(format!(
                "No language server is configured for `.{ext}` files ([tools] lsp_servers)."
            ));
        };
        let key = (language.to_owned(), ctx.project_root.clone());
        let mut clients = self.clients.lock().await;
        if let Some(client) = clients.get(&key) {
            if client.exited().is_none() {
                return Ok((Arc::clone(client), language.to_owned()));
            }
            clients.remove(&key);
        }
        let timeout = Duration::from_secs(ctx.config.lsp_timeout_secs.max(1));
        let start = LspClient::start(
            &server.command,
            &ctx.project_root,
            server.initialization_options.as_ref(),
            timeout,
        );
        let client = tokio::select! {
            () = ctx.cancel.cancelled() => return Err("Cancelled.".to_owned()),
            c = start => c.map_err(|e| format!("The {language} language server did not start: {e}"))?,
        };
        clients.insert(key, Arc::clone(&client));
        Ok((client, language.to_owned()))
    }

    /// Stops every server.
    pub async fn shutdown(&self) {
        let clients: Vec<_> = self.clients.lock().await.drain().map(|(_, c)| c).collect();
        for client in clients {
            client.shutdown().await;
        }
    }
}

/// What `lsp` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LspOperation {
    /// Errors and warnings in the file.
    Diagnostics,
    /// Where the symbol is defined.
    Definition,
    /// Every use of the symbol.
    References,
}

/// Input of `lsp`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LspInput {
    /// `diagnostics`, `definition` or `references`.
    pub operation: LspOperation,
    /// The file.
    pub path: String,
    /// Line of the symbol, from 1 (not needed for `diagnostics`).
    #[serde(default)]
    pub line: Option<u32>,
    /// Column of the symbol, from 1 (not needed for `diagnostics`).
    #[serde(default)]
    pub column: Option<u32>,
}

/// Input of `lsp_rename`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LspRenameInput {
    /// The file the symbol is in.
    pub path: String,
    /// Line of the symbol, from 1.
    pub line: u32,
    /// Column of the symbol, from 1.
    pub column: u32,
    /// The new name.
    pub new_name: String,
}

/// UTF-16 offset of character column `column` (0-based) in `line`.
fn utf16_col(line: &str, column: usize) -> usize {
    line.chars().take(column).map(char::len_utf16).sum()
}

/// Character column of UTF-16 offset `units` in `line`.
fn char_col(line: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in line.chars().enumerate() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    line.chars().count()
}

/// Byte offset of an LSP position in `text`; `None` when the line is past the end.
fn byte_offset(text: &str, line: u64, character: u64) -> Option<usize> {
    let mut start = 0;
    for _ in 0..line {
        start += text[start..].find('\n')? + 1;
    }
    let rest = &text[start..];
    let line_text = &rest[..rest.find('\n').unwrap_or(rest.len())];
    let mut units = 0u64;
    for (i, c) in line_text.char_indices() {
        if units >= character {
            return Some(start + i);
        }
        units += c.len_utf16() as u64;
    }
    Some(start + line_text.len())
}

fn position(text: &str, line: u32, column: u32) -> Result<Value, String> {
    let index = usize::try_from(line.max(1) - 1).unwrap_or(usize::MAX);
    let Some(line_text) = text.lines().nth(index) else {
        return Err(format!(
            "Line {line} is past the end of the file ({} lines).",
            text.lines().count()
        ));
    };
    let col = usize::try_from(column.max(1) - 1).unwrap_or(usize::MAX);
    Ok(json!({"line": index, "character": utf16_col(line_text, col)}))
}

fn language_id(language: &str, path: &Path) -> String {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
    {
        "rs" => "rust".to_owned(),
        "py" => "python".to_owned(),
        "ts" => "typescript".to_owned(),
        "tsx" => "typescriptreact".to_owned(),
        "js" => "javascript".to_owned(),
        "go" => "go".to_owned(),
        _ => language.to_owned(),
    }
}

/// Opens the file at `path` in the server; returns the client, URI, text and diagnostics mark.
async fn open(
    sessions: &LspSessions,
    path: &Path,
    ctx: &ToolContext,
) -> Result<(Arc<LspClient>, String, String, u64), String> {
    let shown = paths::display(path, ctx);
    let real = paths::real(path, ctx);
    let text = match tokio::fs::read_to_string(&real).await {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("{shown} does not exist."));
        }
        Err(e) => return Err(format!("Cannot read {shown}: {e}")),
    };
    let (client, language) = sessions.client(path, ctx).await?;
    let uri = file_uri(&real);
    let mark = client
        .sync(&uri, &language_id(&language, path), &text)
        .await
        .map_err(|e| e.to_string())?;
    Ok((client, uri, text, mark))
}

fn locations(result: &Value) -> Vec<(String, Value)> {
    let one = |v: &Value| -> Option<(String, Value)> {
        let uri = v
            .get("uri")
            .or_else(|| v.get("targetUri"))?
            .as_str()?
            .to_owned();
        let range = v
            .get("targetSelectionRange")
            .or_else(|| v.get("range"))?
            .clone();
        Some((uri, range))
    };
    match result {
        Value::Array(items) => items.iter().filter_map(one).collect(),
        Value::Null => Vec::new(),
        v => one(v).into_iter().collect(),
    }
}

/// `path:line:col: source line` for each location, files read once.
async fn render_locations(found: &[(String, Value)], ctx: &ToolContext) -> String {
    let mut texts: HashMap<String, Option<String>> = HashMap::new();
    let mut out = String::new();
    for (uri, range) in found.iter().take(MAX_LOCATIONS) {
        let line = range
            .pointer("/start/line")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let character = range
            .pointer("/start/character")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let path = uri_path(uri).map(|p| paths::rebase(&p, ctx));
        if !texts.contains_key(uri) {
            let text = match &path {
                Some(p) => tokio::fs::read_to_string(p).await.ok(),
                None => None,
            };
            texts.insert(uri.clone(), text);
        }
        let source = texts
            .get(uri)
            .and_then(Option::as_deref)
            .and_then(|t| t.lines().nth(usize::try_from(line).unwrap_or(usize::MAX)));
        let col = source.map_or(character, |s| {
            char_col(s, usize::try_from(character).unwrap_or(0)) as u64
        });
        let shown = path.map_or_else(|| uri.clone(), |p| paths::display(&p, ctx));
        let _ = writeln!(
            out,
            "{shown}:{}:{}: {}",
            line + 1,
            col + 1,
            source.unwrap_or("").trim()
        );
    }
    if found.len() > MAX_LOCATIONS {
        let _ = writeln!(out, "... and {} more", found.len() - MAX_LOCATIONS);
    }
    out
}

fn render_diagnostics(shown: &str, list: &Value) -> String {
    let items = list.as_array().map(Vec::as_slice).unwrap_or_default();
    if items.is_empty() {
        return format!("No diagnostics in {shown}.");
    }
    let mut out = format!(
        "{} in {shown}:\n",
        if items.len() == 1 {
            "1 diagnostic".to_owned()
        } else {
            format!("{} diagnostics", items.len())
        }
    );
    for d in items {
        let severity = match d.get("severity").and_then(Value::as_u64) {
            Some(1) => "error",
            Some(2) => "warning",
            Some(3) => "info",
            _ => "hint",
        };
        let line = d
            .pointer("/range/start/line")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        let col = d
            .pointer("/range/start/character")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        let code = match d.get("code") {
            Some(Value::String(s)) => format!(" [{s}]"),
            Some(Value::Number(n)) => format!(" [{n}]"),
            _ => String::new(),
        };
        let message = d
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .replace('\n', " ");
        let _ = writeln!(out, "{line}:{col} {severity}{code}: {message}");
    }
    out
}

/// The `lsp` tool.
pub struct LspTool {
    sessions: Arc<LspSessions>,
}

impl LspTool {
    /// A tool using `sessions` (share them with [`LspRenameTool`]).
    pub fn new(sessions: Arc<LspSessions>) -> Self {
        Self { sessions }
    }
}

#[async_trait]
impl Tool for LspTool {
    fn name(&self) -> &'static str {
        "lsp"
    }

    fn description(&self) -> &'static str {
        LSP_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        input::schema::<LspInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn permission_target(
        &self,
        input: &Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: LspInput = input::parse("lsp", input)?;
        Ok(PermissionTarget::Paths {
            paths: paths::targets(&paths::resolve(&input.path, ctx), ctx),
            access: PathAccess::Read,
        })
    }

    async fn run(&self, input: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let input: LspInput = input::parse("lsp", &input)?;
        let path = paths::resolve(&input.path, &ctx);
        let shown = paths::display(&path, &ctx);
        let (client, uri, text, mark) = match open(&self.sessions, &path, &ctx).await {
            Ok(v) => v,
            Err(_) if ctx.cancel.is_cancelled() => return Err(ToolError::Cancelled),
            Err(e) => return Ok(model_error(e)),
        };
        let wait = Duration::from_secs(ctx.config.lsp_timeout_secs.max(1));
        let answer = match input.operation {
            LspOperation::Diagnostics => {
                let list = tokio::select! {
                    () = ctx.cancel.cancelled() => return Err(ToolError::Cancelled),
                    l = client.diagnostics_after(&uri, mark, wait) => l,
                };
                return match list {
                    Some(list) => finish(render_diagnostics(&shown, &list), false, &ctx),
                    None => Ok(model_error(format!(
                        "The language server sent no diagnostics for {shown} within {wait:?}."
                    ))),
                };
            }
            LspOperation::Definition | LspOperation::References => {
                let (Some(line), Some(column)) = (input.line, input.column) else {
                    return Ok(model_error(
                        "`definition` and `references` need `line` and `column`.",
                    ));
                };
                let pos = match position(&text, line, column) {
                    Ok(p) => p,
                    Err(e) => return Ok(model_error(e)),
                };
                let (method, params) = if input.operation == LspOperation::Definition {
                    (
                        "textDocument/definition",
                        json!({"textDocument": {"uri": uri}, "position": pos}),
                    )
                } else {
                    (
                        "textDocument/references",
                        json!({"textDocument": {"uri": uri}, "position": pos, "context": {"includeDeclaration": true}}),
                    )
                };
                tokio::select! {
                    () = ctx.cancel.cancelled() => return Err(ToolError::Cancelled),
                    a = client.request(method, params) => a,
                }
            }
        };
        let result = match answer {
            Ok(r) => r,
            Err(e) => return Ok(model_error(e.to_string())),
        };
        let found = locations(&result);
        if found.is_empty() {
            let what = if input.operation == LspOperation::Definition {
                "definition"
            } else {
                "references"
            };
            return Ok(ok(format!(
                "The language server found no {what} for the symbol at {shown}:{}:{}.",
                input.line.unwrap_or(0),
                input.column.unwrap_or(0)
            )));
        }
        finish(render_locations(&found, &ctx).await, false, &ctx)
    }
}

/// The `lsp_rename` tool.
pub struct LspRenameTool {
    sessions: Arc<LspSessions>,
    files: Arc<FileState>,
}

impl LspRenameTool {
    /// A tool using `sessions`; records written files in `files`.
    pub fn new(sessions: Arc<LspSessions>, files: Arc<FileState>) -> Self {
        Self { sessions, files }
    }

    /// Asks the server for the rename and computes the new text of each file.
    async fn plan(
        &self,
        input: &LspRenameInput,
        ctx: &ToolContext,
    ) -> Result<(Arc<LspClient>, BTreeMap<PathBuf, (String, String)>), String> {
        let new_name = input.new_name.trim();
        if new_name.is_empty() || new_name.chars().any(char::is_whitespace) {
            return Err("`new_name` must be one identifier without spaces.".to_owned());
        }
        let path = paths::resolve(&input.path, ctx);
        let (client, uri, text, _) = open(&self.sessions, &path, ctx).await?;
        let pos = position(&text, input.line, input.column)?;
        let edit = tokio::select! {
            () = ctx.cancel.cancelled() => return Err("Cancelled.".to_owned()),
            r = client.request("textDocument/rename", json!({"textDocument": {"uri": uri}, "position": pos, "newName": new_name})) => r.map_err(|e| e.to_string())?,
        };
        let changes = workspace_edits(&edit)?;
        if changes.is_empty() {
            return Err("The language server found nothing to rename at that position.".to_owned());
        }
        let mut planned = BTreeMap::new();
        for (uri, edits) in changes {
            let Some(file) = uri_path(&uri) else {
                return Err(format!(
                    "The rename touches `{uri}`, which is not a local file."
                ));
            };
            let file = paths::rebase(&paths::normalize(&file), ctx);
            if !file.starts_with(&ctx.project_root) {
                return Err(format!(
                    "The rename touches {}, outside the project; nothing was changed.",
                    file.display()
                ));
            }
            let old = tokio::fs::read_to_string(&file)
                .await
                .map_err(|e| format!("Cannot read {}: {e}", paths::display(&file, ctx)))?;
            let new = apply_edits(&old, &edits).ok_or_else(|| {
                format!(
                    "The language server sent an edit outside {}.",
                    paths::display(&file, ctx)
                )
            })?;
            planned.insert(file, (old, new));
        }
        Ok((client, planned))
    }
}

/// The text edits per URI of a `WorkspaceEdit` (`changes` or `documentChanges`).
fn workspace_edits(edit: &Value) -> Result<BTreeMap<String, Vec<Value>>, String> {
    let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    if let Some(changes) = edit.get("changes").and_then(Value::as_object) {
        for (uri, edits) in changes {
            out.entry(uri.clone())
                .or_default()
                .extend(edits.as_array().cloned().unwrap_or_default());
        }
    }
    if let Some(docs) = edit.get("documentChanges").and_then(Value::as_array) {
        for doc in docs {
            if doc.get("kind").is_some() {
                return Err(
                    "The rename would create, move or delete files; do that with other tools."
                        .to_owned(),
                );
            }
            let Some(uri) = doc.pointer("/textDocument/uri").and_then(Value::as_str) else {
                continue;
            };
            out.entry(uri.to_owned()).or_default().extend(
                doc.get("edits")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            );
        }
    }
    Ok(out)
}

/// Applies LSP text edits (non-overlapping) to `text`; `None` when one is out of range.
fn apply_edits(text: &str, edits: &[Value]) -> Option<String> {
    let mut spans = Vec::new();
    for e in edits {
        let at = |k: &str| {
            e.pointer(&format!("/range/{k}/line"))
                .and_then(Value::as_u64)
                .zip(
                    e.pointer(&format!("/range/{k}/character"))
                        .and_then(Value::as_u64),
                )
        };
        let (sl, sc) = at("start")?;
        let (el, ec) = at("end")?;
        let start = byte_offset(text, sl, sc)?;
        let end = byte_offset(text, el, ec)?;
        if end < start {
            return None;
        }
        spans.push((
            start,
            end,
            e.get("newText")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        ));
    }
    spans.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut out = text.to_owned();
    let mut limit = usize::MAX;
    for (start, end, new) in spans {
        if end > limit {
            return None;
        }
        out.replace_range(start..end, &new);
        limit = start;
    }
    Some(out)
}

#[async_trait]
impl Tool for LspRenameTool {
    fn name(&self) -> &'static str {
        "lsp_rename"
    }

    fn description(&self) -> &'static str {
        RENAME_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        input::schema::<LspRenameInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Edit
    }

    fn permission_target(
        &self,
        input: &Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: LspRenameInput = input::parse("lsp_rename", input)?;
        // The rename may change any file of the project, so the project root is a target too.
        let mut targets = paths::targets(&paths::resolve(&input.path, ctx), ctx);
        targets.push(ctx.project_root.clone());
        Ok(PermissionTarget::Paths {
            paths: targets,
            access: PathAccess::Write,
        })
    }

    async fn preview(
        &self,
        input: &Value,
        ctx: &ToolContext,
    ) -> Result<Option<ApprovalDetail>, ToolError> {
        let input: LspRenameInput = input::parse("lsp_rename", input)?;
        let Ok((_, planned)) = self.plan(&input, ctx).await else {
            return Ok(None);
        };
        let diff: String = planned
            .iter()
            .map(|(p, (old, new))| unified_diff(&paths::display(p, ctx), old, new))
            .collect();
        Ok(Some(ApprovalDetail::FileChange {
            path: paths::resolve(&input.path, ctx),
            diff,
        }))
    }

    async fn run(&self, input: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let input: LspRenameInput = input::parse("lsp_rename", &input)?;
        let (client, planned) = match self.plan(&input, &ctx).await {
            Ok(v) => v,
            Err(_) if ctx.cancel.is_cancelled() => return Err(ToolError::Cancelled),
            Err(e) => return Ok(model_error(e)),
        };
        let mut changed = Vec::new();
        for (path, (_, new)) in &planned {
            let (target, bytes) = (path.clone(), new.clone().into_bytes());
            let written = tokio::task::spawn_blocking(move || replace_file(&target, &bytes))
                .await
                .map_err(|e| ToolError::Internal(e.to_string()))?;
            if let Err(e) = written {
                let done = if changed.is_empty() {
                    String::new()
                } else {
                    format!(" Already changed: {}.", changed.join(", "))
                };
                return Ok(model_error(format!(
                    "Cannot write {}: {e}.{done}",
                    paths::display(path, &ctx)
                )));
            }
            self.files.record(&ctx.thread_id, path);
            if let Some((language, _)) = ctx.config.lsp_server_for(path) {
                let _ = client
                    .sync(&file_uri(path), &language_id(language, path), new)
                    .await;
            }
            changed.push(paths::display(path, &ctx));
        }
        let edits: usize = planned
            .values()
            .map(|(old, new)| {
                similar::TextDiff::from_lines(old, new)
                    .ops()
                    .iter()
                    .filter(|o| o.tag() != similar::DiffTag::Equal)
                    .count()
            })
            .sum();
        Ok(ok(format!(
            "Renamed to `{}` in {} file{} ({edits} changed hunks): {}.",
            input.new_name.trim(),
            changed.len(),
            if changed.len() == 1 { "" } else { "s" },
            changed.join(", ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_columns() {
        let line = "é😀x";
        assert_eq!(utf16_col(line, 2), 3);
        assert_eq!(char_col(line, 3), 2);
        assert_eq!(char_col(line, 99), 3);
        let text = "ab\né😀x = 1\n";
        assert_eq!(byte_offset(text, 1, 3), Some(3 + 2 + 4));
        assert_eq!(byte_offset(text, 9, 0), None);
        assert_eq!(
            position(text, 2, 3).unwrap(),
            json!({"line": 1, "character": 3})
        );
        assert!(position(text, 5, 1).is_err());
    }

    #[test]
    fn edits_apply_from_the_end() {
        let edit = |l: u64, s: u64, e: u64, t: &str| json!({"range": {"start": {"line": l, "character": s}, "end": {"line": l, "character": e}}, "newText": t});
        let text = "let foo = foo + 1;\nfoo\n";
        let out = apply_edits(
            text,
            &[
                edit(0, 4, 7, "bar"),
                edit(0, 10, 13, "bar"),
                edit(1, 0, 3, "bar"),
            ],
        )
        .unwrap();
        assert_eq!(out, "let bar = bar + 1;\nbar\n");
        assert!(
            apply_edits(text, &[edit(0, 4, 8, "x"), edit(0, 6, 9, "y")]).is_none(),
            "overlap"
        );
        assert!(apply_edits(text, &[edit(7, 0, 1, "x")]).is_none());
    }

    #[test]
    fn workspace_edit_shapes() {
        let e = json!({"changes": {"file:///a": [{"x": 1}]}, "documentChanges": [{"textDocument": {"uri": "file:///b", "version": 1}, "edits": [{"y": 2}]}]});
        let m = workspace_edits(&e).unwrap();
        assert_eq!(m.len(), 2);
        assert!(workspace_edits(&json!({"documentChanges": [{"kind": "rename"}]})).is_err());
    }

    #[test]
    fn location_shapes_and_diagnostics() {
        let range =
            json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}});
        assert_eq!(
            locations(&json!({"uri": "file:///a", "range": range})).len(),
            1
        );
        assert_eq!(locations(&json!([{"targetUri": "file:///a", "targetRange": range, "targetSelectionRange": range}])).len(), 1);
        assert_eq!(locations(&Value::Null), Vec::new());
        let d = json!([{"range": range, "severity": 1, "code": "E1", "message": "bad\nthing"}, {"range": range, "message": "m"}]);
        assert_eq!(
            render_diagnostics("a.rs", &d),
            "2 diagnostics in a.rs:\n1:1 error [E1]: bad thing\n1:1 hint: m\n"
        );
        assert_eq!(
            render_diagnostics("a.rs", &json!([])),
            "No diagnostics in a.rs."
        );
    }
}
