//! Running a short program for the web chat's `run_code` tool: the [`CodeRunner`] trait and
//! [`ContainerRunner`], which starts one throwaway container per run through the `docker` or
//! `podman` command line. The code never runs inside the calling process.
//!
//! The container has no network, a read-only root, a small tmpfs work directory, no
//! capabilities, no privilege escalation, a non-root user, and limits on processes, memory, CPU
//! and wall-clock time. A small runner inside the image (`deploy/docker/sandbox/runner.py`)
//! reads one JSON request on stdin, runs the program with its own time limit, and answers one
//! JSON line on stdout: the program's stdout, stderr, exit code and the files it wrote to
//! `out/`. Whatever the container prints, the caller reads at most a fixed number of bytes.

use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;

/// The languages the runner image knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// Python 3.
    Python,
    /// JavaScript on Node.js.
    Javascript,
}

impl Language {
    /// The name in requests and audit rows.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Javascript => "javascript",
        }
    }

    /// `python`, `py`, `javascript`, `js`, `node` (any case).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "python" | "py" | "python3" => Some(Self::Python),
            "javascript" | "js" | "node" => Some(Self::Javascript),
            _ => None,
        }
    }
}

/// A text file put in the work directory before the program starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputFile {
    /// A plain name: letters, digits, `.`, `_`, `-`; no directories.
    pub name: String,
    /// The file's text.
    pub content: String,
}

/// One run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRequest {
    /// The language.
    pub language: Language,
    /// The program text.
    pub code: String,
    /// Files for the program to read.
    pub files: Vec<InputFile>,
}

/// A file the program wrote to `out/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputFile {
    /// Path under `out/`.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// The bytes, or `None` when the file was larger than the limit.
    pub bytes: Option<Vec<u8>>,
}

/// What came back from a run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)] // Independent facts about one run.
pub struct RunOutput {
    /// The program's exit code; `None` when it was killed.
    pub exit_code: Option<i32>,
    /// Its stdout, at most the limit (lossy UTF-8).
    pub stdout: String,
    /// Its stderr, at most the limit (lossy UTF-8).
    pub stderr: String,
    /// stdout was cut.
    pub stdout_truncated: bool,
    /// stderr was cut.
    pub stderr_truncated: bool,
    /// The time limit ended the run.
    pub timed_out: bool,
    /// Files from `out/`, at most the limit.
    pub files: Vec<OutputFile>,
    /// More files were written than are returned.
    pub files_truncated: bool,
    /// Wall-clock time of the whole run, container start included.
    pub duration: Duration,
}

/// Why a run did not happen or gave no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    /// The request breaks a limit or a rule; the message is for the model.
    #[error("{0}")]
    Invalid(String),
    /// The sandbox is not set up or failed (no container engine, no image, no answer).
    #[error("the sandbox is unavailable: {0}")]
    Unavailable(String),
    /// Stopped by the caller.
    #[error("cancelled")]
    Cancelled,
}

/// Runs programs somewhere other than the calling process.
#[async_trait]
pub trait CodeRunner: Send + Sync + 'static {
    /// Short name for logs (`container`, `fake`).
    fn name(&self) -> &'static str;

    /// Runs one program.
    ///
    /// # Errors
    /// [`RunError`]. A program that fails or times out is not an error: see [`RunOutput`].
    async fn run(
        &self,
        request: &RunRequest,
        cancel: &CancellationToken,
    ) -> Result<RunOutput, RunError>;
}

/// The sandbox's settings: what the container command line gets and what comes back.
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxSettings {
    /// `docker` or `podman` (name on `PATH` or full path).
    pub container_cli: String,
    /// Runner image.
    pub image: String,
    /// `--runtime` (e.g. `runsc`); empty = the engine's default.
    pub runtime: String,
    /// Time limit of the program.
    pub timeout: Duration,
    /// MiB of memory.
    pub memory_mb: u32,
    /// `--cpus`.
    pub cpus: f64,
    /// `--pids-limit`.
    pub pids_limit: u32,
    /// MiB of the work tmpfs.
    pub work_mb: u32,
    /// Largest program, bytes.
    pub max_code_bytes: u64,
    /// Input files at most.
    pub max_input_files: u32,
    /// Program and input files together, bytes.
    pub max_input_bytes: u64,
    /// Bytes kept of stdout and of stderr, each.
    pub max_output_bytes: u64,
    /// Files returned at most.
    pub max_files: u32,
    /// Largest file returned, bytes.
    pub max_file_bytes: u64,
}

impl Default for SandboxSettings {
    fn default() -> Self {
        Self {
            container_cli: "docker".to_owned(),
            image: "manthan-sandbox:latest".to_owned(),
            runtime: String::new(),
            timeout: Duration::from_secs(20),
            memory_mb: 256,
            cpus: 1.0,
            pids_limit: 64,
            work_mb: 64,
            max_code_bytes: 100 * 1024,
            max_input_files: 10,
            max_input_bytes: 1024 * 1024,
            max_output_bytes: 64 * 1024,
            max_files: 5,
            max_file_bytes: 512 * 1024,
        }
    }
}

/// Time on top of the program's limit for starting and removing the container.
pub const START_GRACE: Duration = Duration::from_secs(15);

/// Checks a request against the limits before anything starts.
///
/// # Errors
/// [`RunError::Invalid`] with a message for the model.
pub fn validate(request: &RunRequest, s: &SandboxSettings) -> Result<(), RunError> {
    let bad = |m: String| Err(RunError::Invalid(m));
    if request.code.trim().is_empty() {
        return bad("The code is empty.".to_owned());
    }
    if request.code.len() as u64 > s.max_code_bytes {
        return bad(format!(
            "The code is longer than {} bytes.",
            s.max_code_bytes
        ));
    }
    if request.files.len() > s.max_input_files as usize {
        return bad(format!("At most {} input files.", s.max_input_files));
    }
    let total: u64 = request.code.len() as u64
        + request
            .files
            .iter()
            .map(|f| f.content.len() as u64)
            .sum::<u64>();
    if total > s.max_input_bytes {
        return bad(format!(
            "The code and files are larger than {} bytes together.",
            s.max_input_bytes
        ));
    }
    for f in &request.files {
        if !plain_name(&f.name) {
            return bad(format!(
                "`{}` is not a plain file name (letters, digits, `.`, `_`, `-`).",
                f.name
            ));
        }
    }
    Ok(())
}

/// A file name without directories or surprises.
#[must_use]
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !matches!(name, "main.py" | "main.js" | "out")
}

/// The arguments after the container command for one run named `name`.
#[must_use]
pub fn container_args(s: &SandboxSettings, name: &str) -> Vec<String> {
    let mut a: Vec<String> = [
        "run",
        "--rm",
        "--interactive",
        "--name",
        name,
        "--pull",
        "never",
        "--network",
        "none",
        "--read-only",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges",
        "--user",
        "65534:65534",
        "--log-driver",
        "none",
        "--label",
        "manthan.sandbox=1",
        "--env",
        "HOME=/work",
        "--workdir",
        "/work",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let work = format!("/work:rw,nosuid,nodev,size={}m,mode=1777", s.work_mb.max(1));
    a.extend([
        "--tmpfs".to_owned(),
        work,
        "--tmpfs".to_owned(),
        "/tmp:rw,nosuid,nodev,size=16m,mode=1777".to_owned(),
        "--pids-limit".to_owned(),
        s.pids_limit.max(1).to_string(),
        "--memory".to_owned(),
        format!("{}m", s.memory_mb.max(16)),
        "--memory-swap".to_owned(),
        format!("{}m", s.memory_mb.max(16)),
        "--cpus".to_owned(),
        format!("{:.2}", s.cpus.max(0.1)),
        "--ulimit".to_owned(),
        "nofile=256:256".to_owned(),
    ]);
    if !s.runtime.trim().is_empty() {
        a.extend(["--runtime".to_owned(), s.runtime.trim().to_owned()]);
    }
    a.push(s.image.clone());
    a
}

/// What the runner inside the image reads on stdin.
#[derive(Serialize)]
struct Job<'a> {
    language: Language,
    code: &'a str,
    files: &'a [InputFile],
    limits: JobLimits,
}

#[derive(Serialize)]
struct JobLimits {
    timeout_ms: u64,
    max_output_bytes: u64,
    max_files: u32,
    max_file_bytes: u64,
}

/// What the runner answers.
#[derive(Deserialize)]
#[allow(clippy::struct_excessive_bools)]
struct Answer {
    exit_code: Option<i32>,
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
    #[serde(default)]
    stdout_truncated: bool,
    #[serde(default)]
    stderr_truncated: bool,
    #[serde(default)]
    timed_out: bool,
    #[serde(default)]
    files: Vec<AnswerFile>,
    #[serde(default)]
    files_truncated: bool,
}

#[derive(Deserialize)]
#[allow(clippy::struct_excessive_bools)]
struct AnswerFile {
    name: String,
    size: u64,
    #[serde(default)]
    data: Option<String>,
}

/// Cuts `text` to at most `max` bytes on a character boundary; true when it was cut.
fn cut(text: &mut String, max: u64) -> bool {
    let max = usize::try_from(max).unwrap_or(usize::MAX);
    if text.len() <= max {
        return false;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

/// The runner's answer, checked against the limits again (the program could have written it).
///
/// # Errors
/// [`RunError::Unavailable`] when it is not the runner's JSON.
pub fn parse_answer(
    stdout: &[u8],
    s: &SandboxSettings,
    duration: Duration,
) -> Result<RunOutput, RunError> {
    let line = stdout
        .split(|b| *b == b'\n')
        .rev()
        .find(|l| !l.iter().all(u8::is_ascii_whitespace))
        .unwrap_or_default();
    let a: Answer = serde_json::from_slice(line)
        .map_err(|_| RunError::Unavailable("the runner gave no answer".to_owned()))?;
    let mut out = RunOutput {
        exit_code: a.exit_code,
        stdout: a.stdout,
        stderr: a.stderr,
        stdout_truncated: a.stdout_truncated,
        stderr_truncated: a.stderr_truncated,
        timed_out: a.timed_out,
        files: Vec::new(),
        files_truncated: a.files_truncated,
        duration,
    };
    out.stdout_truncated |= cut(&mut out.stdout, s.max_output_bytes);
    out.stderr_truncated |= cut(&mut out.stderr, s.max_output_bytes);
    for f in a.files {
        if out.files.len() >= s.max_files as usize {
            out.files_truncated = true;
            break;
        }
        let name = f.name.trim_start_matches('/').to_owned();
        if name.is_empty() || name.split('/').any(|p| p.is_empty() || p == "..") {
            continue;
        }
        let bytes = f
            .data
            .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
            .filter(|b| b.len() as u64 <= s.max_file_bytes);
        let size = bytes.as_ref().map_or(f.size, |b| b.len() as u64);
        out.files.push(OutputFile { name, size, bytes });
    }
    Ok(out)
}

/// One container per run, through the container command line.
#[derive(Debug, Clone)]
pub struct ContainerRunner {
    settings: SandboxSettings,
}

impl ContainerRunner {
    /// With these settings.
    #[must_use]
    pub fn new(settings: SandboxSettings) -> Self {
        Self { settings }
    }

    /// The settings.
    #[must_use]
    pub fn settings(&self) -> &SandboxSettings {
        &self.settings
    }

    /// Kills and removes the container, whatever state it is in.
    async fn remove(&self, name: &str) {
        let removed = tokio::process::Command::new(&self.settings.container_cli)
            .args(["rm", "--force", name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = tokio::time::timeout(Duration::from_secs(20), removed).await;
    }

    /// The most the caller reads of the container's stdout.
    fn answer_cap(&self) -> u64 {
        let s = &self.settings;
        // Both streams may be escaped up to six times in JSON; files are base64.
        s.max_output_bytes * 12
            + u64::from(s.max_files) * (s.max_file_bytes * 4 / 3 + 1024)
            + 65_536
    }
}

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(mut r: R, max: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = vec![0_u8; 16 * 1024];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = usize::try_from(max)
                    .unwrap_or(usize::MAX)
                    .saturating_sub(out.len());
                out.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
    out
}

#[async_trait]
impl CodeRunner for ContainerRunner {
    fn name(&self) -> &'static str {
        "container"
    }

    async fn run(
        &self,
        request: &RunRequest,
        cancel: &CancellationToken,
    ) -> Result<RunOutput, RunError> {
        let s = &self.settings;
        validate(request, s)?;
        let name = format!("manthan-run-{}", uuid::Uuid::now_v7().simple());
        let job = Job {
            language: request.language,
            code: &request.code,
            files: &request.files,
            limits: JobLimits {
                timeout_ms: u64::try_from(s.timeout.as_millis()).unwrap_or(u64::MAX),
                max_output_bytes: s.max_output_bytes,
                max_files: s.max_files,
                max_file_bytes: s.max_file_bytes,
            },
        };
        let input = serde_json::to_vec(&job)
            .map_err(|_| RunError::Invalid("The request could not be encoded.".to_owned()))?;
        let started = Instant::now();
        let mut child = tokio::process::Command::new(&s.container_cli)
            .args(container_args(s, &name))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| {
                RunError::Unavailable(format!("`{}` could not be started", s.container_cli))
            })?;
        let mut stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let cap = self.answer_cap();
        let work = async {
            if let Some(mut w) = stdin.take() {
                let _ = w.write_all(&input).await;
                let _ = w.shutdown().await;
            }
            let out = async {
                match stdout {
                    Some(r) => read_capped(r, cap).await,
                    None => Vec::new(),
                }
            };
            let err = async {
                match stderr {
                    Some(r) => read_capped(r, 16 * 1024).await,
                    None => Vec::new(),
                }
            };
            let (out, err) = tokio::join!(out, err);
            let status = child.wait().await.ok();
            (out, err, status)
        };
        let limit = s.timeout + START_GRACE;
        let result = tokio::select! {
            () = cancel.cancelled() => None,
            r = tokio::time::timeout(limit, work) => Some(r),
        };
        let Some(result) = result else {
            self.remove(&name).await;
            return Err(RunError::Cancelled);
        };
        let Ok((out, err, status)) = result else {
            self.remove(&name).await;
            return Ok(RunOutput {
                timed_out: true,
                stderr: "The run took too long and was stopped.".to_owned(),
                duration: started.elapsed(),
                ..RunOutput::default()
            });
        };
        let duration = started.elapsed();
        // 125: the engine itself failed (no image, bad option, daemon down).
        if status.and_then(|st| st.code()) == Some(125) || out.is_empty() {
            self.remove(&name).await;
            let text = String::from_utf8_lossy(&err).to_lowercase();
            let why = if text.contains("no such image")
                || text.contains("not found")
                || text.contains("unable to find image")
            {
                format!("the image `{}` is not built on this server", s.image)
            } else if text.contains("cannot connect") || text.contains("daemon") {
                "the container engine is not running".to_owned()
            } else if status.and_then(|st| st.code()) == Some(137) {
                return Ok(RunOutput {
                    stderr: "The run was killed (out of memory?).".to_owned(),
                    duration,
                    ..RunOutput::default()
                });
            } else {
                "the container did not start".to_owned()
            };
            return Err(RunError::Unavailable(why));
        }
        parse_answer(&out, s, duration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(code: &str) -> RunRequest {
        RunRequest {
            language: Language::Python,
            code: code.to_owned(),
            files: Vec::new(),
        }
    }

    #[test]
    fn container_args_lock_the_sandbox_down() {
        let s = SandboxSettings {
            runtime: "runsc".to_owned(),
            ..SandboxSettings::default()
        };
        let a = container_args(&s, "manthan-run-x").join(" ");
        for part in [
            "run --rm --interactive --name manthan-run-x",
            "--pull never",
            "--network none",
            "--read-only",
            "--cap-drop ALL",
            "--security-opt no-new-privileges",
            "--user 65534:65534",
            "--tmpfs /work:rw,nosuid,nodev,size=64m,mode=1777",
            "--pids-limit 64",
            "--memory 256m --memory-swap 256m",
            "--cpus 1.00",
            "--runtime runsc",
        ] {
            assert!(a.contains(part), "{part} missing in {a}");
        }
        assert!(a.ends_with("manthan-sandbox:latest"));
        let plain = container_args(&SandboxSettings::default(), "n").join(" ");
        assert!(!plain.contains("--runtime"));
        assert!(!plain.contains("--volume") && !plain.contains("--mount"));
    }

    #[test]
    fn requests_are_checked_before_anything_starts() {
        let s = SandboxSettings {
            max_code_bytes: 10,
            max_input_bytes: 20,
            max_input_files: 1,
            ..SandboxSettings::default()
        };
        assert!(validate(&req("print(1)"), &s).is_ok());
        assert!(validate(&req("  "), &s).is_err());
        assert!(validate(&req("print(12345678)"), &s).is_err());
        for name in ["../x", "a/b", ".env", "main.py", "", "out"] {
            let mut r = req("print(1)");
            r.files.push(InputFile {
                name: name.to_owned(),
                content: String::new(),
            });
            assert!(validate(&r, &s).is_err(), "{name}");
        }
        let mut r = req("print(1)");
        r.files = vec![
            InputFile {
                name: "a.csv".to_owned(),
                content: "1".to_owned(),
            };
            2
        ];
        assert!(validate(&r, &s).is_err(), "too many files");
        r.files.truncate(1);
        r.files[0].content = "x".repeat(15);
        assert!(validate(&r, &s).is_err(), "too large together");
    }

    #[test]
    fn answers_are_capped_again() {
        let s = SandboxSettings {
            max_output_bytes: 4,
            max_files: 1,
            max_file_bytes: 3,
            ..SandboxSettings::default()
        };
        let line = serde_json::json!({
            "exit_code": 0, "stdout": "héllo world", "stderr": "", "timed_out": false,
            "files": [
                {"name": "a.txt", "size": 2, "data": "aGk="},
                {"name": "b.txt", "size": 2, "data": "aGk="}
            ]
        });
        let text = format!("noise\n{line}\n");
        let out = parse_answer(text.as_bytes(), &s, Duration::from_secs(1)).unwrap();
        assert_eq!(out.stdout, "hél");
        assert!(out.stdout_truncated);
        assert_eq!(out.files.len(), 1);
        assert_eq!(out.files[0].bytes.as_deref(), Some(&b"hi"[..]));
        assert!(out.files_truncated);
        let big = serde_json::json!({"exit_code": 0, "files": [
            {"name": "../../etc/x", "size": 1, "data": "eA=="},
            {"name": "big.bin", "size": 9, "data": "eHh4eHh4eHh4"}
        ]});
        let out = parse_answer(big.to_string().as_bytes(), &s, Duration::ZERO).unwrap();
        assert_eq!(out.files.len(), 1, "the path outside out/ is dropped");
        assert_eq!(out.files[0].bytes, None, "too large to return");
        assert!(parse_answer(b"not json", &s, Duration::ZERO).is_err());
    }

    #[test]
    fn languages_have_short_names() {
        assert_eq!(Language::parse("JS"), Some(Language::Javascript));
        assert_eq!(Language::parse("python3"), Some(Language::Python));
        assert_eq!(Language::parse("ruby"), None);
    }

    /// Runs a real container. Needs Docker and the image from `just sandbox-image`:
    /// `MANTHAN_SANDBOX_TESTS=1 cargo test -p manthan-tools real_container -- --ignored`.
    #[tokio::test]
    #[ignore = "needs a container engine and the sandbox image"]
    async fn real_container_runs_and_is_locked_down() {
        if std::env::var("MANTHAN_SANDBOX_TESTS").as_deref() != Ok("1") {
            return;
        }
        let runner = ContainerRunner::new(SandboxSettings {
            timeout: Duration::from_secs(5),
            ..SandboxSettings::default()
        });
        let none = CancellationToken::new();
        let code = r#"
import os, socket, pathlib
print("uid", os.getuid())
pathlib.Path("out").mkdir(exist_ok=True)
pathlib.Path("out/answer.txt").write_text(open("data.txt").read().upper())
try:
    socket.create_connection(("1.1.1.1", 53), timeout=2)
    print("network: yes")
except OSError:
    print("network: no")
try:
    open("/etc/evil", "w")
    print("root: writable")
except OSError:
    print("root: read-only")
"#;
        let mut r = req(code);
        r.files.push(InputFile {
            name: "data.txt".to_owned(),
            content: "hello".to_owned(),
        });
        let out = runner.run(&r, &none).await.unwrap();
        assert_eq!(out.exit_code, Some(0), "{out:?}");
        assert!(out.stdout.contains("uid 65534"), "{}", out.stdout);
        assert!(out.stdout.contains("network: no"), "{}", out.stdout);
        assert!(out.stdout.contains("root: read-only"), "{}", out.stdout);
        assert_eq!(out.files[0].name, "answer.txt");
        assert_eq!(out.files[0].bytes.as_deref(), Some(&b"HELLO"[..]));

        let js = RunRequest {
            language: Language::Javascript,
            code: "console.log(6 * 7)".to_owned(),
            files: Vec::new(),
        };
        let out = runner.run(&js, &none).await.unwrap();
        assert_eq!(out.stdout.trim(), "42", "{out:?}");

        let out = runner.run(&req("while True: pass"), &none).await.unwrap();
        assert!(out.timed_out, "{out:?}");

        let spam = req("import sys\nfor _ in range(10**6): sys.stdout.write('x' * 100)");
        let out = runner.run(&spam, &none).await.unwrap();
        assert!(out.stdout_truncated);
        assert!(out.stdout.len() as u64 <= runner.settings().max_output_bytes);
    }
}
