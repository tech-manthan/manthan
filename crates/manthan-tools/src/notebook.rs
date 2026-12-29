//! `notebook_edit`: replaces, inserts or deletes one cell of a Jupyter notebook (`.ipynb`).
//!
//! The notebook is written back the way Jupyter writes it (keys sorted, one-space indent,
//! trailing newline), so an edit changes only the cell it names. Outputs of an edited code cell
//! are cleared, because they no longer match its source.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::ApprovalDetail;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::output::{model_error, ok};
use crate::state::FileState;
use crate::write::{changed_error, replace_file, unified_diff};
use crate::{
    PathAccess, PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, input, paths,
};

const DESCRIPTION: &str = "Edit one cell of a Jupyter notebook (.ipynb). `cell` is the cell's \
id or its 0-based index as `read` shows it. edit_mode `replace` (default) sets the cell's source \
(and clears its outputs), `insert` adds a new cell after `cell` (or first when `cell` is left \
out; needs `cell_type`), `delete` removes the cell. Use this instead of `edit` or `write` for \
notebooks.";

/// What to do with the cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EditMode {
    /// Replace the cell's source.
    #[default]
    Replace,
    /// Add a new cell after `cell`.
    Insert,
    /// Remove the cell.
    Delete,
}

/// Kind of cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CellType {
    /// Code.
    Code,
    /// Markdown.
    Markdown,
}

/// Input of `notebook_edit`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotebookEditInput {
    /// Path of the `.ipynb` file.
    pub notebook_path: String,
    /// Cell id, or its 0-based index. Optional only for `insert` (then the cell goes first).
    #[serde(default)]
    pub cell: Option<String>,
    /// The new source (ignored for `delete`).
    #[serde(default)]
    pub new_source: String,
    /// Cell type: required for `insert`; for `replace` changes the type.
    #[serde(default)]
    pub cell_type: Option<CellType>,
    /// `replace`, `insert` or `delete`.
    #[serde(default)]
    pub edit_mode: EditMode,
}

/// The `notebook_edit` tool.
pub struct NotebookEditTool {
    files: Arc<FileState>,
}

impl NotebookEditTool {
    /// Shares `files` with `read`, `write` and `edit`.
    pub fn new(files: Arc<FileState>) -> Self {
        Self { files }
    }
}

/// A planned change: the old and new file text and what the model is told.
struct Planned {
    old: String,
    new: String,
    old_cell: String,
    new_cell: String,
    summary: String,
}

fn source_text(cell: &Value) -> String {
    match cell.get("source") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// Jupyter keeps source as a list of lines, each but the last ending in `\n`.
fn source_lines(text: &str) -> Value {
    Value::Array(
        text.split_inclusive('\n')
            .map(|l| Value::String(l.to_owned()))
            .collect(),
    )
}

/// Index of the cell named by `wanted`: an id first, then a 0-based index.
fn find_cell(cells: &[Value], wanted: &str) -> Option<usize> {
    let wanted = wanted.trim();
    cells
        .iter()
        .position(|c| c.get("id").and_then(Value::as_str) == Some(wanted))
        .or_else(|| wanted.parse::<usize>().ok().filter(|i| *i < cells.len()))
}

fn new_cell_id(cells: &[Value]) -> String {
    loop {
        let id = uuid::Uuid::now_v7().simple().to_string()[24..32].to_owned();
        if !cells
            .iter()
            .any(|c| c.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            return id;
        }
    }
}

fn blank_cell(kind: CellType, id: Option<String>, source: &str) -> Value {
    let mut cell = Map::new();
    if let Some(id) = id {
        cell.insert("id".into(), Value::String(id));
    }
    cell.insert("metadata".into(), json!({}));
    cell.insert("source".into(), source_lines(source));
    match kind {
        CellType::Code => {
            cell.insert("cell_type".into(), json!("code"));
            cell.insert("execution_count".into(), Value::Null);
            cell.insert("outputs".into(), json!([]));
        }
        CellType::Markdown => {
            cell.insert("cell_type".into(), json!("markdown"));
        }
    }
    Value::Object(cell)
}

/// Serialises like nbformat: sorted keys (serde_json's map), indent of one space, final newline.
fn to_notebook_text(nb: &Value) -> Result<String, String> {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    serde::Serialize::serialize(nb, &mut ser).map_err(|e| e.to_string())?;
    let mut text = String::from_utf8(out).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(text)
}

/// Applies the edit to notebook text. `Err` is a message for the model.
fn plan(old: &str, input: &NotebookEditInput) -> Result<Planned, String> {
    let mut nb: Value = serde_json::from_str(old)
        .map_err(|e| format!("The file is not a valid notebook (JSON error: {e})."))?;
    let minor = nb
        .get("nbformat_minor")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let major = nb.get("nbformat").and_then(Value::as_u64).unwrap_or(4);
    let with_ids = major > 4 || (major == 4 && minor >= 5);
    let Some(cells) = nb.get_mut("cells").and_then(Value::as_array_mut) else {
        return Err("The file is not a notebook: it has no `cells` list.".to_owned());
    };
    let locate = |cells: &[Value]| -> Result<usize, String> {
        let Some(wanted) = input.cell.as_deref() else {
            return Err("Name the cell: its id or 0-based index.".to_owned());
        };
        find_cell(cells, wanted).ok_or_else(|| {
            format!(
                "No cell `{}` (the notebook has {} cells, indexes 0 to {}).",
                wanted.trim(),
                cells.len(),
                cells.len().saturating_sub(1)
            )
        })
    };
    let (old_cell, new_cell, summary) = match input.edit_mode {
        EditMode::Replace => {
            let at = locate(cells)?;
            let cell = cells
                .get_mut(at)
                .and_then(Value::as_object_mut)
                .ok_or("That cell is not an object.")?;
            let before = source_text(&Value::Object(cell.clone()));
            cell.insert("source".into(), source_lines(&input.new_source));
            if let Some(kind) = input.cell_type {
                let name = if kind == CellType::Code {
                    "code"
                } else {
                    "markdown"
                };
                cell.insert("cell_type".into(), json!(name));
            }
            if cell.get("cell_type").and_then(Value::as_str) == Some("code") {
                cell.insert("outputs".into(), json!([]));
                cell.insert("execution_count".into(), Value::Null);
            } else {
                cell.remove("outputs");
                cell.remove("execution_count");
            }
            (
                before,
                input.new_source.clone(),
                format!("Replaced cell {at}."),
            )
        }
        EditMode::Insert => {
            let Some(kind) = input.cell_type else {
                return Err("`insert` needs `cell_type` (`code` or `markdown`).".to_owned());
            };
            let at = match input.cell {
                Some(_) => locate(cells)? + 1,
                None => 0,
            };
            let id = with_ids.then(|| new_cell_id(cells));
            let shown = id
                .as_deref()
                .map(|i| format!(" (id {i})"))
                .unwrap_or_default();
            cells.insert(at, blank_cell(kind, id.clone(), &input.new_source));
            (
                String::new(),
                input.new_source.clone(),
                format!("Inserted cell {at}{shown}."),
            )
        }
        EditMode::Delete => {
            let at = locate(cells)?;
            let removed = cells.remove(at);
            (
                source_text(&removed),
                String::new(),
                format!("Deleted cell {at}; {} cells remain.", cells.len()),
            )
        }
    };
    let new = to_notebook_text(&nb)?;
    Ok(Planned {
        old: old.to_owned(),
        new,
        old_cell,
        new_cell,
        summary,
    })
}

fn target_path(input: &NotebookEditInput, ctx: &ToolContext) -> PathBuf {
    paths::resolve(&input.notebook_path, ctx)
}

fn is_notebook(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ipynb"))
}

#[async_trait]
impl Tool for NotebookEditTool {
    fn name(&self) -> &'static str {
        "notebook_edit"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        input::schema::<NotebookEditInput>()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Edit
    }

    fn permission_target(
        &self,
        input: &Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        let input: NotebookEditInput = input::parse("notebook_edit", input)?;
        Ok(PermissionTarget::Paths {
            paths: paths::targets(&target_path(&input, ctx), ctx),
            access: PathAccess::Write,
        })
    }

    async fn preview(
        &self,
        input: &Value,
        ctx: &ToolContext,
    ) -> Result<Option<ApprovalDetail>, ToolError> {
        let input: NotebookEditInput = input::parse("notebook_edit", input)?;
        let path = target_path(&input, ctx);
        let real = paths::real(&path, ctx);
        let Ok(old) = tokio::fs::read_to_string(&real).await else {
            return Ok(None);
        };
        let Ok(planned) = plan(&old, &input) else {
            return Ok(None);
        };
        let shown = paths::display(&path, ctx);
        Ok(Some(ApprovalDetail::FileChange {
            diff: unified_diff(&shown, &planned.old_cell, &planned.new_cell),
            path: real,
        }))
    }

    async fn run(&self, input: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let input: NotebookEditInput = input::parse("notebook_edit", &input)?;
        let path = target_path(&input, &ctx);
        let shown = paths::display(&path, &ctx);
        if !is_notebook(&path) {
            return Ok(model_error(format!(
                "{shown} is not a notebook (.ipynb); use `edit` for other files."
            )));
        }
        let real = paths::real(&path, &ctx);
        let old = match tokio::fs::read_to_string(&real).await {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(model_error(format!("{shown} does not exist.")));
            }
            Err(e) => return Ok(model_error(format!("Cannot read {shown}: {e}"))),
        };
        if let Some(err) = changed_error(&self.files, &real, &shown, &ctx) {
            return Ok(err);
        }
        let planned = match plan(&old, &input) {
            Ok(p) => p,
            Err(message) => return Ok(model_error(message)),
        };
        if planned.new == planned.old {
            return Ok(ok(format!(
                "{} Nothing changed in {shown}.",
                planned.summary
            )));
        }
        let bytes = planned.new.clone().into_bytes();
        let target = real.clone();
        let written = tokio::task::spawn_blocking(move || replace_file(&target, &bytes))
            .await
            .map_err(|e| ToolError::Internal(e.to_string()))?;
        if let Err(e) = written {
            return Ok(model_error(format!("Cannot write {shown}: {e}")));
        }
        self.files.record(&ctx.thread_id, &real);
        Ok(ok(format!(
            "{} in {shown}.",
            planned.summary.trim_end_matches('.')
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nb() -> String {
        to_notebook_text(&json!({
            "cells": [
                {"cell_type": "markdown", "id": "intro", "metadata": {}, "source": ["# Title\n", "text"]},
                {"cell_type": "code", "id": "c1", "metadata": {}, "execution_count": 3,
                 "outputs": [{"output_type": "stream", "name": "stdout", "text": ["1\n"]}], "source": "print(1)"}
            ],
            "metadata": {}, "nbformat": 4, "nbformat_minor": 5
        }))
        .unwrap()
    }

    fn input(
        cell: Option<&str>,
        src: &str,
        kind: Option<CellType>,
        mode: EditMode,
    ) -> NotebookEditInput {
        NotebookEditInput {
            notebook_path: "a.ipynb".into(),
            cell: cell.map(str::to_owned),
            new_source: src.into(),
            cell_type: kind,
            edit_mode: mode,
        }
    }

    fn cells(text: &str) -> Vec<Value> {
        serde_json::from_str::<Value>(text).unwrap()["cells"]
            .as_array()
            .unwrap()
            .clone()
    }

    #[test]
    fn replace_by_id_or_index_clears_outputs() {
        for name in ["c1", "1"] {
            let p = plan(
                &nb(),
                &input(Some(name), "print(2)\nprint(3)", None, EditMode::Replace),
            )
            .unwrap();
            let c = cells(&p.new);
            assert_eq!(c[1]["source"], json!(["print(2)\n", "print(3)"]));
            assert_eq!(c[1]["outputs"], json!([]));
            assert_eq!(c[1]["execution_count"], Value::Null);
            assert_eq!(p.old_cell, "print(1)");
            assert_eq!(c[0], cells(&nb())[0], "other cells unchanged");
        }
    }

    #[test]
    fn replace_can_change_the_type() {
        let p = plan(
            &nb(),
            &input(
                Some("c1"),
                "now text",
                Some(CellType::Markdown),
                EditMode::Replace,
            ),
        )
        .unwrap();
        let c = cells(&p.new);
        assert_eq!(c[1]["cell_type"], "markdown");
        assert!(c[1].get("outputs").is_none());
    }

    #[test]
    fn insert_after_and_first_with_new_ids() {
        let p = plan(
            &nb(),
            &input(
                Some("intro"),
                "x = 1",
                Some(CellType::Code),
                EditMode::Insert,
            ),
        )
        .unwrap();
        let c = cells(&p.new);
        assert_eq!(c.len(), 3);
        assert_eq!(c[1]["source"], json!(["x = 1"]));
        assert_eq!(c[1]["id"].as_str().unwrap().len(), 8);
        let p = plan(
            &nb(),
            &input(None, "top", Some(CellType::Markdown), EditMode::Insert),
        )
        .unwrap();
        assert_eq!(cells(&p.new)[0]["source"], json!(["top"]));
        let err = plan(&nb(), &input(None, "x", None, EditMode::Insert))
            .err()
            .unwrap();
        assert!(err.contains("cell_type"), "{err}");
    }

    #[test]
    fn delete_and_errors() {
        let p = plan(&nb(), &input(Some("0"), "", None, EditMode::Delete)).unwrap();
        assert_eq!(cells(&p.new).len(), 1);
        assert_eq!(p.old_cell, "# Title\ntext");
        let err = plan(&nb(), &input(Some("9"), "", None, EditMode::Delete))
            .err()
            .unwrap();
        assert!(
            err.contains("No cell `9`") && err.contains("2 cells"),
            "{err}"
        );
        assert!(plan(&nb(), &input(None, "", None, EditMode::Replace)).is_err());
        assert!(
            plan("{not json", &input(Some("0"), "", None, EditMode::Replace))
                .err()
                .unwrap()
                .contains("not a valid notebook")
        );
        assert!(
            plan("{}", &input(Some("0"), "", None, EditMode::Replace))
                .err()
                .unwrap()
                .contains("no `cells`")
        );
    }

    #[test]
    fn writing_back_unchanged_keeps_the_file_byte_for_byte() {
        let text = nb();
        let nbv: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(to_notebook_text(&nbv).unwrap(), text);
    }

    #[test]
    fn old_notebooks_get_no_cell_ids() {
        let old = to_notebook_text(
            &json!({"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 2}),
        )
        .unwrap();
        let p = plan(
            &old,
            &input(None, "a", Some(CellType::Code), EditMode::Insert),
        )
        .unwrap();
        assert!(cells(&p.new)[0].get("id").is_none());
    }
}
