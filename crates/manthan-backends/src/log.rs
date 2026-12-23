//! Sidecar output → `{data.dir}/sidecars/<model>.log` (0600) and tracing at debug level, without
//! prompts and without the API key (T-PRIV-03).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use manthan_config::Secret;
use manthan_flags::{EvalContext, Flags, FlagsExt};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

/// The rest of a longer line is dropped.
const MAX_LINE: usize = 8 * 1024;
/// A full log becomes `<model>.log.1`, replacing the one before.
const MAX_FILE: u64 = 10 * 1024 * 1024;

/// What request text looks like in llama-server's output.
const PROMPT_MARKS: [&str; 12] = [
    "\"prompt\"",
    "\"messages\"",
    "\"content\"",
    "\"input\"",
    "\"text\"",
    "\"arguments\"",
    "prompt: ",
    "prompt = ",
    "request: {",
    "response: {",
    "<|im_start|>",
    "parsed message",
];

pub(crate) struct SidecarLog {
    model: String,
    path: PathBuf,
    file: Mutex<(File, u64)>,
    key: Secret<String>,
    flags: Arc<dyn Flags>,
}

impl SidecarLog {
    /// Starts a new file; the previous run stays as `<model>.log.1`.
    pub fn create(
        dir: &Path,
        model: &str,
        key: Secret<String>,
        flags: Arc<dyn Flags>,
    ) -> io::Result<Arc<Self>> {
        let path = dir.join(format!("{model}.log"));
        let file = rotate(&path)?;
        Ok(Arc::new(Self {
            model: model.to_owned(),
            path,
            file: Mutex::new((file, 0)),
            key,
            flags,
        }))
    }

    /// Copies a pipe until it closes. Always reads on, so the sidecar never blocks on a full pipe.
    pub async fn pump(self: Arc<Self>, pipe: impl AsyncRead + Unpin) {
        let mut pipe = BufReader::new(pipe);
        let mut line = Vec::new();
        loop {
            let (used, ended) = match pipe.fill_buf().await {
                Ok([]) | Err(_) => break,
                Ok(bytes) => {
                    let end = bytes.iter().position(|b| *b == b'\n');
                    let part = &bytes[..end.unwrap_or(bytes.len())];
                    let room = MAX_LINE - line.len();
                    line.extend_from_slice(&part[..part.len().min(room)]);
                    (part.len() + usize::from(end.is_some()), end.is_some())
                }
            };
            pipe.consume(used);
            if ended {
                self.write(&line);
                line.clear();
            }
        }
        if !line.is_empty() {
            self.write(&line);
        }
    }

    fn write(&self, line: &[u8]) {
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end();
        let private = PROMPT_MARKS.iter().any(|mark| line.contains(mark));
        if private && !self.flags.privacy_log_prompts(&EvalContext::default()) {
            return;
        }
        let line = line.replace(self.key.expose(), "<redacted>");
        tracing::debug!(target: "manthan_backends::sidecar", model = self.model, "{line}");
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if file.1 > MAX_FILE
            && let Ok(new) = rotate(&self.path)
        {
            *file = (new, 0);
        }
        file.1 += line.len() as u64 + 1;
        // A full disk must not stop the model; the line is in tracing.
        let _ = writeln!(file.0, "{line}");
    }
}

/// Always a new file (`create_new`), so it is private (mode 0600, or an owner-only ACL) and no
/// planted symlink is followed.
fn rotate(path: &Path) -> io::Result<File> {
    match std::fs::rename(path, path.with_extension("log.1")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    manthan_os::fs::open_private(OpenOptions::new().write(true).create_new(true), path)
}

#[cfg(test)]
mod tests {
    use manthan_flags::testing::StaticFlags;
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn logs_are_private_and_hold_no_prompt_and_no_key() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.b.log");
        let long = "x".repeat(3 * MAX_LINE);
        let output = format!(
            "I srv loading model\nkey is KEY123\n{{\"prompt\":\"SENTINEL\"}}\n{long}\nlast line"
        );
        let create = |flags| {
            let key = Secret::new("KEY123".to_owned());
            SidecarLog::create(tmp.path(), "a.b", key, flags).unwrap()
        };
        create(StaticFlags::with([])).pump(output.as_bytes()).await;
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[..2], ["I srv loading model", "key is <redacted>"]);
        assert_eq!(
            (lines[2].len(), lines[3], lines.len()),
            (MAX_LINE, "last line", 4)
        );
        assert!(
            manthan_os::fs::is_private(&path).unwrap(),
            "{:?}",
            manthan_os::fs::access(&path)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let flags = StaticFlags::with([("privacy.log_prompts", json!(true))]);
        create(flags).pump(output.as_bytes()).await;
        assert!(std::fs::read_to_string(&path).unwrap().contains("SENTINEL"));
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("a.b.log.1")).unwrap(),
            text
        );
    }
}
