//! External programs (`ffmpeg`, `ffprobe`, `whisper-cli`): found on `PATH` or named in
//! config, started directly (never through a shell), with a timeout, capped output, no stdin,
//! and killed on cancel.
//!
//! Every argument is a separate `OsString`, so a file name from the model can never become
//! shell text or an extra option: paths are absolute (they cannot start with `-`) and `ffmpeg`
//! inputs carry the `file:` protocol prefix.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio_util::sync::CancellationToken;

use crate::MediaError;

/// One program run: what to start, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramCall {
    /// The program (absolute path once found).
    pub program: PathBuf,
    /// Arguments, each passed as is.
    pub args: Vec<OsString>,
    /// Working directory (`None`: the agent's own).
    pub cwd: Option<PathBuf>,
    /// Directory the program may write to (its scratch directory), for a sandbox policy.
    pub writable: Option<PathBuf>,
}

/// Rewrites a program call before it starts, e.g. to run it inside the OS sandbox with no
/// network. An error refuses the run; its message is shown to the model.
pub trait CommandWrapper: Send + Sync + 'static {
    /// The call to start instead of `call`.
    ///
    /// # Errors
    /// A message saying why the program may not run.
    fn wrap(&self, call: ProgramCall) -> Result<ProgramCall, String>;
}

/// A finished run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramOutput {
    /// Exit code (`None`: killed by a signal).
    pub code: Option<i32>,
    /// Standard output, at most the cap given.
    pub stdout: Vec<u8>,
    /// Standard error, at most [`STDERR_CAP`] bytes.
    pub stderr: Vec<u8>,
    /// Standard output was longer than the cap (the rest was read and dropped).
    pub stdout_cut: bool,
}

impl ProgramOutput {
    /// `true` when the program exited with code 0.
    #[must_use]
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// The last lines of standard error, for an error message.
    #[must_use]
    pub fn stderr_tail(&self) -> String {
        let text = String::from_utf8_lossy(&self.stderr);
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let start = lines.len().saturating_sub(5);
        lines[start..].join("; ")
    }
}

/// Bytes of standard error kept.
pub const STDERR_CAP: usize = 64 * 1024;

/// Finds `name` on `PATH` (with the usual extensions on Windows). A name with a path
/// separator is checked as given.
#[must_use]
pub fn find_program(name: &Path) -> Option<PathBuf> {
    if name.components().count() > 1 || name.is_absolute() {
        return is_executable(name).then(|| name.to_owned());
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
        if cfg!(windows) {
            for ext in ["exe", "cmd", "bat"] {
                let with = candidate.with_extension(ext);
                if is_executable(&with) {
                    return Some(with);
                }
            }
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// Starts `call` (through `wrapper` when given) and waits for it, at most `timeout`. Standard
/// output beyond `stdout_cap` bytes is read and dropped. Cancelling kills the program.
///
/// # Errors
/// `MissingTool` when the program cannot start, `Failed` on timeout or a refused wrap,
/// `Cancelled` when `cancel` fires.
pub async fn run(
    call: ProgramCall,
    wrapper: Option<&Arc<dyn CommandWrapper>>,
    timeout: Duration,
    stdout_cap: usize,
    cancel: &CancellationToken,
) -> Result<ProgramOutput, MediaError> {
    let name = call.program.file_name().map_or_else(
        || call.program.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let call = match wrapper {
        Some(w) => w.wrap(call).map_err(MediaError::Failed)?,
        None => call,
    };
    let mut command = tokio::process::Command::new(&call.program);
    command
        .args(&call.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = &call.cwd {
        command.current_dir(dir);
    }
    let mut child = command
        .spawn()
        .map_err(|e| MediaError::MissingTool(format!("cannot start {name}: {e}")))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let work = async {
        let (out, err, status) = tokio::join!(
            read_capped(stdout, stdout_cap),
            read_capped(stderr, STDERR_CAP),
            child.wait()
        );
        (out, err, status)
    };
    tokio::select! {
        () = cancel.cancelled() => Err(MediaError::Cancelled),
        () = tokio::time::sleep(timeout) => Err(MediaError::Failed(format!(
            "{name} did not finish within {} s (media.program_timeout_secs)",
            timeout.as_secs()
        ))),
        ((stdout, stdout_cut), (stderr, _), status) = work => {
            let status = status
                .map_err(|e| MediaError::Failed(format!("waiting for {name}: {e}")))?;
            Ok(ProgramOutput { code: status.code(), stdout, stderr, stdout_cut })
        }
    }
    // Dropping `child` (on cancel or timeout) kills the program: `kill_on_drop`.
}

/// Reads all of `pipe`, keeping the first `cap` bytes.
async fn read_capped<R: AsyncRead + Unpin>(pipe: Option<R>, cap: usize) -> (Vec<u8>, bool) {
    let Some(mut pipe) = pipe else {
        return (Vec::new(), false);
    };
    let mut kept = Vec::new();
    let mut cut = false;
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = cap.saturating_sub(kept.len());
                if n > room {
                    cut = true;
                }
                kept.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
    (kept, cut)
}

/// `path` for an `ffmpeg` input or output: absolute, with the `file:` protocol, so a name
/// like `http://x` or `concat:a|b` is a plain file.
#[must_use]
pub fn ffmpeg_file(path: &Path) -> OsString {
    let mut out = OsString::from("file:");
    out.push(path.as_os_str());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_found_on_path_or_not_at_all() {
        assert!(find_program(Path::new("manthan-no-such-program-xyz")).is_none());
        assert!(find_program(Path::new("/no/such/dir/prog")).is_none());
        #[cfg(unix)]
        assert!(find_program(Path::new("sh")).is_some());
    }

    #[test]
    fn ffmpeg_inputs_carry_the_file_protocol() {
        assert_eq!(
            ffmpeg_file(Path::new("/tmp/http:x.mp4")),
            OsString::from("file:/tmp/http:x.mp4")
        );
    }

    #[test]
    fn stderr_tail_keeps_the_last_lines() {
        let out = ProgramOutput {
            code: Some(1),
            stdout: Vec::new(),
            stderr: b"a\n\nb\nc\nd\ne\nf\ng\n".to_vec(),
            stdout_cut: false,
        };
        assert_eq!(out.stderr_tail(), "c; d; e; f; g");
        assert!(!out.success());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_is_capped_and_timeouts_and_cancel_kill() {
        let sh = find_program(Path::new("sh")).unwrap();
        let call = |script: &str| ProgramCall {
            program: sh.clone(),
            args: vec!["-c".into(), script.into()],
            cwd: None,
            writable: None,
        };
        let cancel = CancellationToken::new();
        let out = run(
            call("printf 0123456789; echo oops >&2; exit 3"),
            None,
            Duration::from_secs(10),
            4,
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(out.stdout, b"0123");
        assert!(out.stdout_cut);
        assert_eq!(out.code, Some(3));
        assert_eq!(out.stderr_tail(), "oops");

        let slow = run(
            call("sleep 30"),
            None,
            Duration::from_millis(200),
            10,
            &cancel,
        )
        .await;
        assert!(matches!(slow, Err(MediaError::Failed(m)) if m.contains("did not finish")));

        let cancelled = CancellationToken::new();
        let c2 = cancelled.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            c2.cancel();
        });
        let started = std::time::Instant::now();
        let r = run(
            call("sleep 30"),
            None,
            Duration::from_secs(60),
            10,
            &cancelled,
        )
        .await;
        assert_eq!(r, Err(MediaError::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    #[allow(clippy::items_after_statements)] // the wrapper sits next to its check
    async fn a_missing_program_or_refused_wrap_is_an_error() {
        let cancel = CancellationToken::new();
        let missing = ProgramCall {
            program: PathBuf::from("/no/such/program"),
            args: Vec::new(),
            cwd: None,
            writable: None,
        };
        let r = run(missing.clone(), None, Duration::from_secs(5), 10, &cancel).await;
        assert!(matches!(r, Err(MediaError::MissingTool(_))), "{r:?}");

        struct Refuse;
        impl CommandWrapper for Refuse {
            fn wrap(&self, _call: ProgramCall) -> Result<ProgramCall, String> {
                Err("the sandbox is not available".to_owned())
            }
        }
        let wrapper: Arc<dyn CommandWrapper> = Arc::new(Refuse);
        let r = run(missing, Some(&wrapper), Duration::from_secs(5), 10, &cancel).await;
        assert_eq!(
            r,
            Err(MediaError::Failed(
                "the sandbox is not available".to_owned()
            ))
        );
    }
}
