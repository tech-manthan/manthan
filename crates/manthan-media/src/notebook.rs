//! Jupyter notebooks (`.ipynb`, nbformat 4): each cell's source, then its outputs (stream
//! text, results, errors with the ANSI colours removed), output images as image parts.

use std::fmt::Write as _;

use base64::Engine as _;
use serde_json::Value;

use crate::{Converted, MediaError, MediaKind, Part, Range, images};

/// Characters of one output kept (the rest is cut with a note).
const MAX_OUTPUT_CHARS: usize = 20_000;

/// A string or a list of strings (notebook text fields), joined.
fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// Text without ANSI escape sequences (tracebacks are coloured).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn capped(text: &str) -> String {
    let text = text.trim_end();
    if text.chars().count() > MAX_OUTPUT_CHARS {
        let mut cut: String = text.chars().take(MAX_OUTPUT_CHARS).collect();
        cut.push_str("\n[output cut]");
        cut
    } else {
        text.to_owned()
    }
}

struct Ctx {
    max_side: u32,
    budget: u32,
    images: Vec<Part>,
    skipped: u32,
}

fn output(out: &mut String, ctx: &mut Ctx, cell: usize, value: &Value) {
    let kind = value
        .get("output_type")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "stream" => {
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("stdout");
            let text = capped(&strip_ansi(&text_of(
                value.get("text").unwrap_or(&Value::Null),
            )));
            if !text.is_empty() {
                let _ = writeln!(out, "Output ({name}):\n```\n{text}\n```\n");
            }
        }
        "execute_result" | "display_data" => {
            let data = value.get("data").cloned().unwrap_or(Value::Null);
            let mut shown = false;
            for mime in ["image/png", "image/jpeg"] {
                let Some(b64) = data.get(mime).map(text_of) else {
                    continue;
                };
                shown = true;
                if ctx.budget == 0 {
                    ctx.skipped += 1;
                    let _ = writeln!(out, "[Image output of cell {cell} not included]\n");
                    break;
                }
                let cleaned: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
                let label = format!("output of cell {cell}");
                match base64::engine::general_purpose::STANDARD
                    .decode(cleaned.as_bytes())
                    .map_err(|e| MediaError::Invalid(e.to_string()))
                    .and_then(|bytes| images::prepare(&bytes, ctx.max_side))
                {
                    Ok(p) => {
                        ctx.budget -= 1;
                        ctx.images.push(p.into_part(label.clone()));
                        let _ = writeln!(out, "[Image: {label}]\n");
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[Image output of cell {cell} unreadable: {e}]\n");
                    }
                }
                break;
            }
            if let Some(md) = data.get("text/markdown") {
                let _ = writeln!(out, "Result:\n{}\n", capped(&text_of(md)));
            } else if let Some(plain) = data.get("text/plain") {
                let _ = writeln!(
                    out,
                    "Result:\n```\n{}\n```\n",
                    capped(&strip_ansi(&text_of(plain)))
                );
            } else if !shown && data.get("text/html").is_some() {
                let _ = writeln!(out, "Result: (HTML output)\n");
            }
        }
        "error" => {
            let name = value
                .get("ename")
                .and_then(Value::as_str)
                .unwrap_or("Error");
            let msg = value.get("evalue").and_then(Value::as_str).unwrap_or("");
            let trace: Vec<String> = value
                .get("traceback")
                .and_then(Value::as_array)
                .map(|t| t.iter().filter_map(Value::as_str).map(strip_ansi).collect())
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "Error: {name}: {msg}\n```\n{}\n```\n",
                capped(&trace.join("\n"))
            );
        }
        _ => {}
    }
}

/// Converts a notebook: cells `range.pages` (all when unset).
///
/// # Errors
/// `Invalid` when the file is not nbformat 4 JSON.
#[allow(clippy::too_many_lines)] // one pass over the cells and their outputs
pub fn notebook(
    bytes: &[u8],
    range: &Range,
    max_side: u32,
    max_images: u32,
) -> Result<Converted, MediaError> {
    let nb: Value = serde_json::from_slice(bytes)
        .map_err(|e| MediaError::Invalid(format!("notebook JSON: {e}")))?;
    let format = nb.get("nbformat").and_then(Value::as_u64).unwrap_or(0);
    if format < 4 {
        return Err(MediaError::Invalid(format!(
            "nbformat {format} notebooks are not read (convert it with `jupyter nbconvert --to notebook`)"
        )));
    }
    let cells = nb
        .get("cells")
        .and_then(Value::as_array)
        .ok_or_else(|| MediaError::Invalid("notebook has no `cells` list".to_owned()))?;
    let language = nb
        .pointer("/metadata/kernelspec/language")
        .or_else(|| nb.pointer("/metadata/language_info/name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let total = cells.len();
    let (first, last) = match range.pages {
        Some((a, b)) => (a.max(1) as usize, (b.max(a.max(1)) as usize).min(total)),
        None => (1, total),
    };
    let mut ctx = Ctx {
        max_side,
        budget: max_images,
        images: Vec::new(),
        skipped: 0,
    };
    let mut out = format!(
        "Notebook with {total} cells{}.\n\n",
        if language.is_empty() {
            String::new()
        } else {
            format!(" ({language})")
        }
    );
    for n in first..=last {
        let Some(cell) = cells.get(n - 1) else { break };
        let kind = cell
            .get("cell_type")
            .and_then(Value::as_str)
            .unwrap_or("raw");
        let source = text_of(cell.get("source").unwrap_or(&Value::Null));
        match kind {
            "code" => {
                let count = cell
                    .get("execution_count")
                    .and_then(Value::as_u64)
                    .map_or(String::new(), |c| format!(" [{c}]"));
                let _ = writeln!(
                    out,
                    "## Cell {n} (code){count}\n```{language}\n{}\n```\n",
                    source.trim_end()
                );
                for o in cell
                    .get("outputs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    output(&mut out, &mut ctx, n, o);
                }
            }
            "markdown" => {
                let _ = writeln!(out, "## Cell {n} (markdown)\n{}\n", source.trim_end());
            }
            other => {
                let _ = writeln!(
                    out,
                    "## Cell {n} ({other})\n```\n{}\n```\n",
                    source.trim_end()
                );
            }
        }
    }
    let mut omitted = Vec::new();
    if last < total {
        omitted.push(format!(
            "cells {}–{total} (read with pages \"{}-{total}\")",
            last + 1,
            last + 1
        ));
    }
    if first > 1 {
        omitted.push(format!("cells 1–{}", (first - 1).min(total)));
    }
    if ctx.skipped > 0 {
        omitted.push(format!(
            "{} output images (the image limit was reached)",
            ctx.skipped
        ));
    }
    let mut parts = vec![Part::Text {
        text: out.trim_end().to_owned(),
    }];
    parts.extend(ctx.images);
    Ok(Converted {
        kind: MediaKind::Notebook,
        parts,
        omitted: (!omitted.is_empty()).then(|| omitted.join("; ")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_is_stripped() {
        assert_eq!(strip_ansi("\u{1b}[0;31mError\u{1b}[0m: x"), "Error: x");
        assert_eq!(text_of(&serde_json::json!(["a\n", "b"])), "a\nb");
    }

    #[test]
    fn old_or_broken_notebooks_are_refused() {
        assert!(matches!(
            notebook(br#"{"nbformat": 3, "worksheets": []}"#, &Range::default(), 100, 1),
            Err(MediaError::Invalid(m)) if m.contains("nbformat 3")
        ));
        assert!(notebook(b"{", &Range::default(), 100, 1).is_err());
        assert!(notebook(br#"{"nbformat": 4}"#, &Range::default(), 100, 1).is_err());
    }

    #[test]
    fn cells_outputs_errors_and_ranges() {
        let nb = serde_json::json!({
            "nbformat": 4,
            "metadata": {"kernelspec": {"language": "python"}},
            "cells": [
                {"cell_type": "markdown", "source": ["# Title"]},
                {"cell_type": "code", "execution_count": 1, "source": "print(1)",
                 "outputs": [{"output_type": "stream", "name": "stdout", "text": ["1\n"]}]},
                {"cell_type": "code", "source": "1/0", "outputs": [{"output_type": "error",
                 "ename": "ZeroDivisionError", "evalue": "division by zero",
                 "traceback": ["\u{1b}[31mTraceback\u{1b}[0m"]}]},
                {"cell_type": "code", "source": "x", "outputs": [{"output_type": "execute_result",
                 "data": {"text/plain": "42", "image/png": "!!notbase64"}}]},
            ]
        });
        let bytes = serde_json::to_vec(&nb).unwrap();
        let c = notebook(&bytes, &Range::default(), 100, 4).unwrap();
        let Part::Text { text } = &c.parts[0] else {
            panic!()
        };
        assert!(text.contains("Notebook with 4 cells (python)"), "{text}");
        assert!(
            text.contains("## Cell 2 (code) [1]\n```python\nprint(1)\n```"),
            "{text}"
        );
        assert!(text.contains("Output (stdout):\n```\n1\n```"), "{text}");
        assert!(
            text.contains("Error: ZeroDivisionError: division by zero\n```\nTraceback"),
            "{text}"
        );
        assert!(text.contains("Image output of cell 4 unreadable"), "{text}");
        assert!(text.contains("Result:\n```\n42\n```"), "{text}");
        assert!(c.omitted.is_none());
        let some = notebook(
            &bytes,
            &Range {
                pages: Some((2, 2)),
                seconds: None,
            },
            100,
            4,
        )
        .unwrap();
        assert_eq!(
            some.omitted.as_deref(),
            Some("cells 3–4 (read with pages \"3-4\"); cells 1–1")
        );
    }
}
