//! A small Language Server Protocol client: JSON-RPC 2.0 over a child's stdin and stdout with
//! `Content-Length` framing. It answers the few requests servers send to clients, keeps the
//! diagnostics the server publishes, and tracks which documents are open.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Notify, oneshot};

/// Largest message accepted from a server.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LspError {
    /// The server could not start or has exited.
    #[error("the language server is not running: {0}")]
    NotRunning(String),
    /// No answer in time.
    #[error("the language server did not answer within {0:?}")]
    Timeout(Duration),
    /// The server answered with an error.
    #[error("the language server answered with an error: {0}")]
    Server(String),
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>;

/// One running language server.
pub struct LspClient {
    stdin: tokio::sync::Mutex<ChildStdin>,
    child: Mutex<Option<Child>>,
    next_id: AtomicI64,
    pending: Pending,
    diagnostics: Arc<Mutex<HashMap<String, (u64, Value)>>>,
    published: Arc<Notify>,
    dead: Arc<Mutex<Option<String>>>,
    open: Mutex<HashMap<String, (i32, String)>>,
    timeout: Duration,
}

async fn read_message<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Value>, String> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = Some(
                value
                    .trim()
                    .parse()
                    .map_err(|_| format!("bad Content-Length `{}`", value.trim()))?,
            );
        }
    }
    let length = length.ok_or("a message without Content-Length")?;
    if length > MAX_MESSAGE_BYTES {
        return Err(format!("a message of {length} bytes is too large"));
    }
    let mut body = vec![0; length];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| format!("not JSON: {e}"))
}

fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

impl LspClient {
    #[allow(clippy::too_many_lines)] // one reader loop with its message dispatch
    /// Starts `command` in `root` and runs `initialize` / `initialized`.
    ///
    /// # Errors
    /// `NotRunning` when the program cannot start; `Timeout` or `Server` from `initialize`.
    pub async fn start(
        command: &[String],
        root: &Path,
        options: Option<&Value>,
        timeout: Duration,
    ) -> Result<Arc<Self>, LspError> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| LspError::NotRunning("no command configured".to_owned()))?;
        let mut child = Command::new(program)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| LspError::NotRunning(format!("{program}: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| LspError::NotRunning("no stdin".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LspError::NotRunning("no stdout".to_owned()))?;
        let client = Arc::new(Self {
            stdin: tokio::sync::Mutex::new(stdin),
            child: Mutex::new(Some(child)),
            next_id: AtomicI64::new(1),
            pending: Arc::default(),
            diagnostics: Arc::default(),
            published: Arc::new(Notify::new()),
            dead: Arc::default(),
            open: Mutex::default(),
            timeout,
        });
        let weak = Arc::downgrade(&client);
        let pending = Arc::clone(&client.pending);
        let diagnostics = Arc::clone(&client.diagnostics);
        let published = Arc::clone(&client.published);
        let dead = Arc::clone(&client.dead);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut seq = 0u64;
            let why = loop {
                let message = match read_message(&mut reader).await {
                    Ok(Some(m)) => m,
                    Ok(None) => break "the language server exited".to_owned(),
                    Err(e) => break format!("the language server sent {e}"),
                };
                let method = message.get("method").and_then(Value::as_str);
                let id = message.get("id").cloned();
                match (method, id) {
                    (Some(method), Some(id)) => {
                        // A request from the server: answer what a plain editor would.
                        let reply = match method {
                            "workspace/configuration" => {
                                let n = message
                                    .pointer("/params/items")
                                    .and_then(Value::as_array)
                                    .map_or(0, Vec::len);
                                json!({"jsonrpc": "2.0", "id": id, "result": vec![Value::Null; n]})
                            }
                            "window/workDoneProgress/create"
                            | "client/registerCapability"
                            | "client/unregisterCapability"
                            | "window/showMessageRequest" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": null})
                            }
                            _ => {
                                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported"}})
                            }
                        };
                        if let Some(client) = weak.upgrade() {
                            let _ = client.write(&reply).await;
                        }
                    }
                    (Some("textDocument/publishDiagnostics"), None) => {
                        if let Some(uri) = message.pointer("/params/uri").and_then(Value::as_str) {
                            seq += 1;
                            let list = message
                                .pointer("/params/diagnostics")
                                .cloned()
                                .unwrap_or(json!([]));
                            diagnostics
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .insert(uri.to_owned(), (seq, list));
                            published.notify_waiters();
                        }
                    }
                    (_, None) => {}
                    (None, Some(id)) => {
                        let Some(id) = id.as_i64() else { continue };
                        let sender = pending
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&id);
                        if let Some(sender) = sender {
                            let answer = match message.get("error") {
                                Some(e) => Err(e
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("unknown error")
                                    .to_owned()),
                                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                            };
                            let _ = sender.send(answer);
                        }
                    }
                }
            };
            *dead.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
            pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            published.notify_waiters();
        });
        let root_uri = file_uri(root);
        let params = json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "workspaceFolders": [{"uri": root_uri, "name": root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()}],
            "initializationOptions": options.cloned().unwrap_or(Value::Null),
            "capabilities": {
                "general": {"positionEncodings": ["utf-16"]},
                "textDocument": {
                    "publishDiagnostics": {"relatedInformation": false},
                    "definition": {"linkSupport": true},
                    "references": {},
                    "rename": {"prepareSupport": false},
                    "synchronization": {"didSave": false}
                },
                "workspace": {"workspaceEdit": {"documentChanges": true}, "configuration": true, "workspaceFolders": true}
            }
        });
        client.request("initialize", params).await?;
        client.notify("initialized", json!({})).await?;
        Ok(client)
    }

    /// `Some(reason)` once the server has exited.
    pub fn exited(&self) -> Option<String> {
        self.dead
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn write(&self, message: &Value) -> Result<(), LspError> {
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(&frame(message))
            .await
            .map_err(|e| LspError::NotRunning(e.to_string()))?;
        stdin
            .flush()
            .await
            .map_err(|e| LspError::NotRunning(e.to_string()))
    }

    /// Sends a notification.
    ///
    /// # Errors
    /// `NotRunning` when the server has exited.
    pub async fn notify(&self, method: &str, params: Value) -> Result<(), LspError> {
        if let Some(why) = self.exited() {
            return Err(LspError::NotRunning(why));
        }
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    /// Sends a request and waits for its answer.
    ///
    /// # Errors
    /// `NotRunning`, `Timeout` or `Server`.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, LspError> {
        if let Some(why) = self.exited() {
            return Err(LspError::NotRunning(why));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, tx);
        if let Err(e) = self
            .write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await
        {
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(message))) => Err(LspError::Server(message)),
            Ok(Err(_)) => Err(LspError::NotRunning(
                self.exited()
                    .unwrap_or_else(|| "the language server exited".to_owned()),
            )),
            Err(_) => {
                self.pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                let _ = self.notify("$/cancelRequest", json!({"id": id})).await;
                Err(LspError::Timeout(self.timeout))
            }
        }
    }

    /// Opens `uri` with `text`, or sends the new text if it is open and changed.
    /// Returns the diagnostics sequence number before the change (see [`Self::diagnostics_after`]).
    ///
    /// # Errors
    /// `NotRunning`.
    pub async fn sync(&self, uri: &str, language: &str, text: &str) -> Result<u64, LspError> {
        let before = self
            .diagnostics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(uri)
            .map_or(0, |d| d.0);
        let change = {
            let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
            match open.get_mut(uri) {
                Some((_, old)) if old == text => None,
                Some((version, old)) => {
                    *version += 1;
                    text.clone_into(old);
                    Some((false, *version))
                }
                None => {
                    open.insert(uri.to_owned(), (1, text.to_owned()));
                    Some((true, 1))
                }
            }
        };
        match change {
            None => {}
            Some((true, version)) => {
                self.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": language, "version": version, "text": text}})).await?;
            }
            Some((false, version)) => {
                self.notify("textDocument/didChange", json!({"textDocument": {"uri": uri, "version": version}, "contentChanges": [{"text": text}]})).await?;
            }
        }
        Ok(before)
    }

    /// The diagnostics of `uri` published after sequence `after`, waiting up to `wait`; the
    /// latest known ones (maybe older) when none arrive in time.
    pub async fn diagnostics_after(&self, uri: &str, after: u64, wait: Duration) -> Option<Value> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.published.notified();
            let current = self
                .diagnostics
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(uri)
                .cloned();
            if let Some((seq, list)) = &current
                && *seq > after
            {
                return Some(list.clone());
            }
            if self.exited().is_some() || tokio::time::timeout_at(deadline, notified).await.is_err()
            {
                return current.map(|c| c.1);
            }
        }
    }

    /// Asks the server to shut down and exit; kills it if it does not.
    pub async fn shutdown(&self) {
        if self.exited().is_none() {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                self.request("shutdown", Value::Null),
            )
            .await;
            let _ = self.notify("exit", Value::Null).await;
        }
        let child = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut child) = child
            && tokio::time::timeout(Duration::from_secs(2), child.wait())
                .await
                .is_err()
        {
            let _ = child.kill().await;
        }
    }
}

/// `file://` URI of an absolute path.
pub fn file_uri(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map_or_else(|()| format!("file://{}", path.display()), |u| u.to_string())
}

/// Path of a `file://` URI.
pub fn uri_path(uri: &str) -> Option<std::path::PathBuf> {
    url::Url::parse(uri).ok()?.to_file_path().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn framing_round_trips_and_rejects_bad_headers() {
        let msg = json!({"jsonrpc": "2.0", "id": 1, "result": "é"});
        let mut bytes = frame(&msg);
        bytes.extend_from_slice(b"Content-Type: x\r\nContent-Length: 2\r\n\r\n{}");
        let mut reader = BufReader::new(&bytes[..]);
        assert_eq!(read_message(&mut reader).await.unwrap(), Some(msg));
        assert_eq!(read_message(&mut reader).await.unwrap(), Some(json!({})));
        assert_eq!(read_message(&mut reader).await.unwrap(), None);
        for bad in [
            &b"X: 1\r\n\r\n{}"[..],
            b"Content-Length: nope\r\n\r\n",
            b"Content-Length: 999999999999\r\n\r\n",
            b"Content-Length: 3\r\n\r\n{]}",
        ] {
            assert!(read_message(&mut BufReader::new(bad)).await.is_err());
        }
    }

    #[test]
    fn uris() {
        let p = if cfg!(windows) {
            Path::new("C:\\a b\\c.rs")
        } else {
            Path::new("/a b/c.rs")
        };
        let uri = file_uri(p);
        assert!(
            uri.starts_with("file:///") && uri.contains("a%20b"),
            "{uri}"
        );
        assert_eq!(uri_path(&uri).as_deref(), Some(p));
        assert!(uri_path("https://x/").is_none());
    }
}
