//! Running one hook: a command (stdin JSON, capped stdout and stderr, a timeout after which
//! the whole process group is killed) or an HTTP POST (guarded, capped, never redirected).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};

/// A command about to start, before and after the sandbox wraps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookCommand {
    /// Program (`sh`, `cmd`, or what the sandbox puts in front).
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Working directory (the project root).
    pub cwd: PathBuf,
    /// Variables set on top of the inherited environment (or of an empty one).
    pub env: BTreeMap<String, String>,
    /// Inherited variables removed (provider keys, `tools.bash_env_remove`).
    pub env_remove: Vec<String>,
    /// Start from an empty environment.
    pub clear_env: bool,
}

impl HookCommand {
    /// `command` run by the user's shell: `sh -c` on Unix, `cmd /C` on Windows.
    #[must_use]
    pub fn shell(command: &str, cwd: PathBuf) -> Self {
        #[cfg(windows)]
        let (program, args) = ("cmd".to_owned(), vec!["/C".to_owned(), command.to_owned()]);
        #[cfg(not(windows))]
        let (program, args) = ("sh".to_owned(), vec!["-c".to_owned(), command.to_owned()]);
        Self {
            program,
            args,
            cwd,
            env: BTreeMap::new(),
            env_remove: Vec::new(),
            clear_env: false,
        }
    }
}

/// Wraps hook commands before they start: the OS sandbox, when it is on. Core implements it
/// over `manthan_sandbox::Sandbox::wrap`.
pub trait CommandWrapper: Send + Sync + 'static {
    /// The command that runs `command` confined. `Err`: it must not run (the reason is shown).
    fn wrap(&self, command: HookCommand) -> Result<HookCommand, String>;
}

/// How a hook's process or request ended, before its output is interpreted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Raw {
    /// The command exited.
    Exited {
        code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    /// The command or request ran past its timeout (the process group was killed).
    TimedOut,
    /// It could not start, or the HTTP request failed or was refused.
    Failed(String),
    /// A 2xx HTTP answer.
    Answered(String),
}

/// Runs `command` with `stdin` as its input.
pub(crate) async fn run_command(
    command: HookCommand,
    stdin: Vec<u8>,
    timeout: Duration,
    max_output: u64,
) -> Raw {
    let mut cmd = tokio::process::Command::new(&command.program);
    cmd.args(&command.args)
        .current_dir(&command.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if command.clear_env {
        cmd.env_clear();
    }
    for name in &command.env_remove {
        cmd.env_remove(name);
    }
    cmd.envs(&command.env);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => return Raw::Failed(format!("cannot start {}: {e}", command.program)),
    };
    let group = TreeKill(child.id());
    let (Some(mut input), Some(out), Some(err)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Raw::Failed("the hook's pipes could not be opened".to_owned());
    };
    let cap = usize::try_from(max_output).unwrap_or(usize::MAX);
    let stdout = tokio::spawn(read_capped(out, cap));
    let stderr = tokio::spawn(read_capped(err, cap));
    // A hook that never reads its stdin must not block us: write in the background.
    let writer = tokio::spawn(async move {
        let _ = input.write_all(&stdin).await;
        let _ = input.shutdown().await;
    });
    let status = tokio::time::timeout(timeout, child.wait()).await;
    writer.abort();
    let Ok(status) = status else {
        group.kill();
        let _ = child.kill().await;
        stdout.abort();
        stderr.abort();
        return Raw::TimedOut;
    };
    // Something the hook started in the background may still hold the pipes open: give the
    // readers a moment, then end the group so they see the end of the output.
    let (mut stdout, mut stderr) = (stdout, stderr);
    let first = tokio::time::timeout(
        Duration::from_millis(200),
        futures::future::join(&mut stdout, &mut stderr),
    )
    .await;
    let read = if let Ok(read) = first {
        Some(read)
    } else {
        group.kill();
        tokio::time::timeout(
            Duration::from_secs(2),
            futures::future::join(&mut stdout, &mut stderr),
        )
        .await
        .ok()
    };
    group.kill();
    stdout.abort();
    stderr.abort();
    let text = |r: Result<Vec<u8>, tokio::task::JoinError>| {
        r.map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    };
    let (out, err) = match read {
        Some((out, err)) => (text(out), text(err)),
        None => (String::new(), String::new()),
    };
    match status {
        Ok(status) => Raw::Exited {
            code: status.code(),
            stdout: out,
            stderr: err,
        },
        Err(e) => Raw::Failed(format!("waiting for the hook failed: {e}")),
    }
}

/// Reads up to `cap` bytes and drains the rest, so the writer never blocks on a full pipe.
async fn read_capped(mut from: impl AsyncRead + Unpin, cap: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = [0_u8; 8192];
    loop {
        match from.read(&mut buf).await {
            Ok(0) | Err(_) => return kept,
            Ok(n) => {
                let room = cap.saturating_sub(kept.len());
                kept.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
}

/// Kills the process group of a hook (its whole tree, unless something left the group) when
/// asked and when dropped, so an interrupted turn leaves nothing running.
struct TreeKill(Option<u32>);

impl TreeKill {
    fn kill(&self) {
        let Some(pid) = self.0 else {
            return;
        };
        #[cfg(unix)]
        {
            // The child leads its own group (`process_group(0)`), so `-pid` names the group.
            let _ = std::process::Command::new("kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(not(any(unix, windows)))]
        let _ = pid;
    }
}

impl Drop for TreeKill {
    fn drop(&mut self) {
        self.kill();
    }
}

/// POSTs `body` to `url` with `headers`.
pub(crate) async fn run_http(
    client: &reqwest::Client,
    url: &str,
    headers: &BTreeMap<String, String>,
    body: Vec<u8>,
    timeout: Duration,
    max_output: u64,
) -> Raw {
    let url = match crate::net::check_url(url) {
        Ok(url) => url,
        Err(e) => return Raw::Failed(e),
    };
    let mut request = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body);
    for (name, value) in headers {
        match expand_env(value) {
            Ok(value) => request = request.header(name.as_str(), value),
            Err(var) => {
                return Raw::Failed(format!("header {name} names ${{{var}}}, which is not set"));
            }
        }
    }
    let exchange = async {
        let response = request
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        let status = response.status();
        let body = crate::net::read_capped(response, max_output).await?;
        let text = String::from_utf8_lossy(&body).into_owned();
        if status.is_success() {
            Ok(text)
        } else {
            let mut message = format!("answered {status}");
            let snippet: String = text.trim().chars().take(200).collect();
            if !snippet.is_empty() {
                message.push_str(": ");
                message.push_str(&snippet);
            }
            Err(message)
        }
    };
    match tokio::time::timeout(timeout, exchange).await {
        Err(_) => Raw::TimedOut,
        Ok(Err(e)) => Raw::Failed(e),
        Ok(Ok(text)) => Raw::Answered(text),
    }
}

/// Replaces `${VAR}` with the variable's value. `Err(VAR)` when one is not set.
pub(crate) fn expand_env(value: &str) -> Result<String, String> {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return Ok(out);
        };
        let name = &after[..end];
        let value = std::env::var(name).map_err(|_| name.to_owned())?;
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_expansion() {
        // PATH is set in every test environment.
        let path = std::env::var("PATH").unwrap();
        assert_eq!(expand_env("x ${PATH} y").unwrap(), format!("x {path} y"));
        assert_eq!(expand_env("no vars").unwrap(), "no vars");
        assert_eq!(expand_env("open ${PATH").unwrap(), "open ${PATH");
        assert_eq!(
            expand_env("${MANTHAN_SURELY_UNSET_VAR_42}").unwrap_err(),
            "MANTHAN_SURELY_UNSET_VAR_42"
        );
    }
}
