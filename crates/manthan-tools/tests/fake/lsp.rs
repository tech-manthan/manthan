//! A fake language server for tests: LSP over stdin/stdout, plain-text "analysis".
//!
//! - Diagnostics: every line containing `ERROR` gives an error, `WARN` a warning.
//! - Definition: the first line `fn <word>` in any open document.
//! - References: every whole-word use of the word in every open document.
//! - Rename: replaces every whole-word use in every open document (`changes` form for the
//!   first document, `documentChanges` for the others); renaming to `boom` answers an error.
//! - `FAKE_LSP_MODE=silent` never answers requests; `crash` exits after `initialize`.
//!
//! Before answering `initialize` it sends a `workspace/configuration` request, as real servers
//! do, and checks that the client answers it.

#![allow(missing_docs, clippy::too_many_lines)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};

use serde_json::{Value, json};

fn read(input: &mut impl BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            length = v.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn send(message: &Value) {
    let body = message.to_string();
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{body}", body.len());
    let _ = out.flush();
}

fn word_at(text: &str, line: usize, character: usize) -> Option<String> {
    let l: Vec<char> = text.lines().nth(line)?.chars().collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    if !l.get(character).copied().is_some_and(is_word) {
        return None;
    }
    let start = (0..=character)
        .rev()
        .take_while(|i| is_word(l[*i]))
        .last()?;
    let end = (character..l.len()).take_while(|i| is_word(l[*i])).last()? + 1;
    Some(l[start..end].iter().collect())
}

fn uses(text: &str, word: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        let w: Vec<char> = word.chars().collect();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let mut i = 0;
        while i + w.len() <= chars.len() {
            if chars[i..i + w.len()] == w[..]
                && (i == 0 || !is_word(chars[i - 1]))
                && chars.get(i + w.len()).is_none_or(|c| !is_word(*c))
            {
                out.push((n, i));
                i += w.len();
            } else {
                i += 1;
            }
        }
    }
    out
}

fn range(line: usize, start: usize, len: usize) -> Value {
    json!({"start": {"line": line, "character": start}, "end": {"line": line, "character": start + len}})
}

fn publish(uri: &str, text: &str) {
    let mut list = Vec::new();
    for (n, line) in text.lines().enumerate() {
        for (needle, severity) in [("ERROR", 1), ("WARN", 2)] {
            if let Some(at) = line.find(needle) {
                list.push(json!({"range": range(n, at, needle.len()), "severity": severity, "code": "fake", "message": format!("found {needle}")}));
            }
        }
    }
    send(
        &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": list}}),
    );
}

fn main() {
    let mode = std::env::var("FAKE_LSP_MODE").unwrap_or_default();
    let mut input = BufReader::new(std::io::stdin().lock());
    let mut docs: BTreeMap<String, String> = BTreeMap::new();
    while let Some(msg) = read(&mut input) {
        let method = msg
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let id = msg.get("id").cloned();
        let p = msg.get("params").cloned().unwrap_or(Value::Null);
        let uri = p
            .pointer("/textDocument/uri")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let at = || {
            let line = usize::try_from(
                p.pointer("/position/line")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            )
            .unwrap_or(0);
            let ch = usize::try_from(
                p.pointer("/position/character")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            )
            .unwrap_or(0);
            (line, ch)
        };
        if mode == "silent" && method != "initialize" && method != "exit" && id.is_some() {
            continue;
        }
        let result = match method.as_str() {
            "initialize" => {
                send(
                    &json!({"jsonrpc": "2.0", "id": "cfg-1", "method": "workspace/configuration", "params": {"items": [{"section": "fake"}]}}),
                );
                let answer = read(&mut input);
                let ok = answer
                    .as_ref()
                    .and_then(|a| a.get("result"))
                    .is_some_and(|r| r == &json!([null]));
                if !ok {
                    eprintln!("bad configuration answer: {answer:?}");
                    std::process::exit(3);
                }
                json!({"capabilities": {"textDocumentSync": 1, "definitionProvider": true, "referencesProvider": true, "renameProvider": true}})
            }
            "initialized" | "$/cancelRequest" => continue,
            "textDocument/didOpen" => {
                let text = p
                    .pointer("/textDocument/text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                publish(&uri, &text);
                docs.insert(uri, text);
                if mode == "crash" {
                    std::process::exit(1);
                }
                continue;
            }
            "textDocument/didChange" => {
                let text = p
                    .pointer("/contentChanges/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                publish(&uri, &text);
                docs.insert(uri, text);
                continue;
            }
            "textDocument/definition" => {
                let (line, ch) = at();
                let word = docs.get(&uri).and_then(|t| word_at(t, line, ch));
                let found = word.and_then(|w| {
                    docs.iter().find_map(|(u, t)| {
                        t.lines().enumerate().find_map(|(n, l)| {
                            l.find(&format!("fn {w}"))
                                .map(|c| json!({"uri": u, "range": range(n, c + 3, w.len())}))
                        })
                    })
                });
                found.unwrap_or(Value::Null)
            }
            "textDocument/references" => {
                let (line, ch) = at();
                match docs.get(&uri).and_then(|t| word_at(t, line, ch)) {
                    Some(w) => Value::Array(docs.iter().flat_map(|(u, t)| { let w = w.clone(); uses(t, &w).into_iter().map(move |(n, c)| json!({"uri": u, "range": range(n, c, w.chars().count())}))}).collect()),
                    None => json!([]),
                }
            }
            "textDocument/rename" => {
                let new = p
                    .get("newName")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if new == "boom" {
                    send(
                        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "cannot rename to boom"}}),
                    );
                    continue;
                }
                let (line, ch) = at();
                match docs.get(&uri).and_then(|t| word_at(t, line, ch)) {
                    Some(w) => {
                        let mut changes = serde_json::Map::new();
                        let mut doc_changes = Vec::new();
                        for (i, (u, t)) in docs.iter().enumerate() {
                            let edits: Vec<Value> = uses(t, &w).into_iter().map(|(n, c)| json!({"range": range(n, c, w.chars().count()), "newText": new})).collect();
                            if edits.is_empty() {
                                continue;
                            }
                            if i == 0 {
                                changes.insert(u.clone(), Value::Array(edits));
                            } else {
                                doc_changes.push(json!({"textDocument": {"uri": u, "version": null}, "edits": edits}));
                            }
                        }
                        json!({"changes": changes, "documentChanges": doc_changes})
                    }
                    None => Value::Null,
                }
            }
            "shutdown" => Value::Null,
            "exit" => return,
            _ => {
                if let Some(id) = id {
                    send(
                        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unknown method"}}),
                    );
                }
                continue;
            }
        };
        if let Some(id) = id {
            send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
        }
    }
}
