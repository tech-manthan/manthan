//! The chat's `run_code` tool: the model's arguments, the limits on runs at once, and what the
//! model and the person get back. The run itself happens in a [`CodeRunner`] (a throwaway
//! container), never in the server process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use manthan_config::RunCodeConfig;
use manthan_tools::code_runner::{
    CodeRunner, InputFile, Language, RunOutput, RunRequest, SandboxSettings,
};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

/// `run_code`.
pub const RUN_CODE: &str = "run_code";

/// The sandbox settings of `[chat.run_code]`.
#[must_use]
pub fn sandbox_settings(c: &RunCodeConfig) -> SandboxSettings {
    SandboxSettings {
        container_cli: c.container_cli.clone(),
        image: c.image.clone(),
        runtime: c.runtime.clone(),
        timeout: c.timeout,
        memory_mb: c.memory_mb,
        cpus: c.cpus,
        pids_limit: c.pids_limit,
        work_mb: c.work_mb,
        max_code_bytes: c.max_code_bytes,
        max_input_files: c.max_input_files,
        max_input_bytes: c.max_input_bytes,
        max_output_bytes: c.max_output_bytes,
        max_files: c.max_files,
        max_file_bytes: c.max_file_bytes,
    }
}

/// The runner and the limits on runs at once.
pub struct CodeRuns {
    runner: Arc<dyn CodeRunner>,
    global: Arc<Semaphore>,
    per_user: Arc<Mutex<HashMap<Uuid, u32>>>,
    per_user_max: u32,
}

impl std::fmt::Debug for CodeRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeRuns")
            .field("runner", &self.runner.name())
            .field("free", &self.global.available_permits())
            .finish_non_exhaustive()
    }
}

/// A run slot; freed when dropped.
pub struct Slot {
    _global: OwnedSemaphorePermit,
    per_user: Arc<Mutex<HashMap<Uuid, u32>>>,
    user: Uuid,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut map = self.per_user.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = map.get_mut(&self.user) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                map.remove(&self.user);
            }
        }
    }
}

/// Why no slot was free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    /// This person already runs as many as allowed.
    You,
    /// The server runs as many as allowed.
    Server,
}

impl CodeRuns {
    /// `max_concurrent` runs at once, `per_user_max` of them per person (each at least 1).
    #[must_use]
    pub fn new(runner: Arc<dyn CodeRunner>, max_concurrent: u32, per_user_max: u32) -> Self {
        Self {
            runner,
            global: Arc::new(Semaphore::new(max_concurrent.max(1) as usize)),
            per_user: Arc::default(),
            per_user_max: per_user_max.max(1),
        }
    }

    /// The runner.
    #[must_use]
    pub fn runner(&self) -> Arc<dyn CodeRunner> {
        self.runner.clone()
    }

    /// A slot for `user` now, or why not.
    ///
    /// # Errors
    /// [`Busy`].
    pub fn try_start(&self, user: Uuid) -> Result<Slot, Busy> {
        let mut map = self.per_user.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = map.get(&user).copied().unwrap_or(0);
        if mine >= self.per_user_max {
            return Err(Busy::You);
        }
        let permit = self
            .global
            .clone()
            .try_acquire_owned()
            .map_err(|_| Busy::Server)?;
        map.insert(user, mine + 1);
        Ok(Slot {
            _global: permit,
            per_user: self.per_user.clone(),
            user,
        })
    }
}

/// The tool definition the model gets.
#[must_use]
pub fn definition() -> (&'static str, Value) {
    (
        "Run a short Python or JavaScript program in an isolated sandbox with no network and \
         get its stdout, stderr and exit code. Files you pass are in the working directory; \
         files the program writes to `out/` are returned to the person. Use it to calculate, \
         test code or transform data.",
        json!({
            "type": "object",
            "properties": {
                "language": {"type": "string", "enum": ["python", "javascript"]},
                "code": {"type": "string", "description": "The whole program"},
                "files": {
                    "type": "array",
                    "description": "Text files for the program to read",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": {"type": "string"},
                            "content": {"type": "string"}
                        },
                        "required": ["name", "content"]
                    }
                }
            },
            "required": ["language", "code"]
        }),
    )
}

/// The model's arguments as a run.
///
/// # Errors
/// A message for the model.
pub fn parse_args(args: &Value) -> Result<RunRequest, String> {
    let language = args
        .get("language")
        .and_then(Value::as_str)
        .and_then(Language::parse)
        .ok_or_else(|| "`language` must be `python` or `javascript`.".to_owned())?;
    let code = args
        .get("code")
        .and_then(Value::as_str)
        .ok_or_else(|| "`code` is missing.".to_owned())?
        .to_owned();
    let mut files = Vec::new();
    for f in args
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(content)) = (
            f.get("name").and_then(Value::as_str),
            f.get("content").and_then(Value::as_str),
        ) else {
            return Err("Each file needs a `name` and a `content`.".to_owned());
        };
        files.push(InputFile {
            name: name.to_owned(),
            content: content.to_owned(),
        });
    }
    Ok(RunRequest {
        language,
        code,
        files,
    })
}

/// A short media type of a returned file, by its extension.
#[must_use]
pub fn media_type(name: &str) -> &'static str {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "py" => "text/x-python",
        "js" => "text/javascript",
        _ => "application/octet-stream",
    }
}

/// The result label of a run, for the audit row and the metric.
#[must_use]
pub fn result_label(out: &RunOutput) -> &'static str {
    if out.timed_out {
        "timeout"
    } else if out.exit_code == Some(0) {
        "ok"
    } else {
        "failed"
    }
}

/// What the model reads of a run.
#[must_use]
pub fn model_text(out: &RunOutput) -> String {
    let mut t = String::new();
    if out.timed_out {
        t.push_str("The run hit the time limit and was stopped.\n");
    }
    t.push_str("exit code: ");
    t.push_str(
        &out.exit_code
            .map_or_else(|| "none (killed)".to_owned(), |c| c.to_string()),
    );
    t.push('\n');
    t.push_str("stdout:\n");
    t.push_str(&out.stdout);
    if out.stdout_truncated {
        t.push_str("\n[stdout cut at the limit]");
    }
    if !out.stderr.is_empty() {
        t.push_str("\nstderr:\n");
        t.push_str(&out.stderr);
        if out.stderr_truncated {
            t.push_str("\n[stderr cut at the limit]");
        }
    }
    if !out.files.is_empty() {
        t.push_str("\nfiles written to out/ (given to the person): ");
        let names: Vec<String> = out
            .files
            .iter()
            .map(|f| format!("{} ({} bytes)", f.name, f.size))
            .collect();
        t.push_str(&names.join(", "));
    }
    t
}

/// The fields of the stored tool part: output, exit code and files (small ones with their
/// bytes, base64).
#[must_use]
pub fn record(language: Language, out: &RunOutput) -> Value {
    let files: Vec<Value> = out
        .files
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "size": f.size,
                "media_type": media_type(&f.name),
                "data_base64": f.bytes.as_ref().map(|b| base64::engine::general_purpose::STANDARD.encode(b)),
            })
        })
        .collect();
    json!({
        "language": language.as_str(),
        "exit_code": out.exit_code,
        "stdout": out.stdout,
        "stderr": out.stderr,
        "stdout_truncated": out.stdout_truncated,
        "stderr_truncated": out.stderr_truncated,
        "timed_out": out.timed_out,
        "files": files,
        "files_truncated": out.files_truncated,
        "duration_ms": u64::try_from(out.duration.as_millis()).unwrap_or(u64::MAX),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_limited_per_person_and_in_all() {
        let runs = CodeRuns::new(
            Arc::new(manthan_tools::testing::FakeCodeRunner::default()),
            2,
            1,
        );
        let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let first = runs.try_start(a).unwrap();
        assert_eq!(runs.try_start(a).err(), Some(Busy::You));
        let second = runs.try_start(b).unwrap();
        assert_eq!(runs.try_start(c).err(), Some(Busy::Server));
        drop(first);
        let _again = runs.try_start(a).unwrap();
        drop(second);
        assert!(runs.try_start(c).is_ok());
    }

    #[test]
    fn arguments_are_read_strictly() {
        let r = parse_args(&json!({"language": "py", "code": "print(1)",
            "files": [{"name": "a.csv", "content": "1,2"}]}))
        .unwrap();
        assert_eq!(r.language, Language::Python);
        assert_eq!(r.files.len(), 1);
        assert!(parse_args(&json!({"language": "ruby", "code": "x"})).is_err());
        assert!(parse_args(&json!({"language": "js"})).is_err());
        assert!(
            parse_args(&json!({"language": "js", "code": "1", "files": [{"name": "a"}]})).is_err()
        );
    }

    #[test]
    fn results_say_what_happened() {
        let out = RunOutput {
            exit_code: Some(0),
            stdout: "42\n".into(),
            files: vec![manthan_tools::code_runner::OutputFile {
                name: "a.csv".into(),
                size: 3,
                bytes: Some(b"1,2".to_vec()),
            }],
            ..RunOutput::default()
        };
        assert_eq!(result_label(&out), "ok");
        assert!(model_text(&out).contains("a.csv (3 bytes)"));
        let r = record(Language::Python, &out);
        assert_eq!(r["files"][0]["data_base64"], "MSwy");
        assert_eq!(r["files"][0]["media_type"], "text/csv");
        let late = RunOutput {
            timed_out: true,
            ..RunOutput::default()
        };
        assert_eq!(result_label(&late), "timeout");
    }
}
