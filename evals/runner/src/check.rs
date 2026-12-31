//! Running a task's checker on a finished repo copy.
//!
//! `check.sh` runs under `bash` with the copy as working directory and these variables:
//!
//! | Variable | Value |
//! |---|---|
//! | `EVAL_ANSWER` | a file holding the agent's final answer (empty when it gave none) |
//! | `EVAL_RUN` | a JSON file with what the agent did ([`AgentRun`]: tools used, compactions, ...) |
//! | `EVAL_ORIGINAL` | the pristine sample repo, to compare files against |
//! | `EVAL_TASK_DIR` | the task directory (mutants and other checker data) |
//! | `EVAL_LIB` | `tasks/lib.sh`, shared helpers to `source` |
//!
//! Exit status 0 means solved. Checkers must be deterministic and need no network.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::agent::AgentRun;
use crate::task::Task;
use crate::workdir::TempDir;

/// Most checker output kept in the report.
const MAX_OUTPUT: usize = 4_000;

/// Variables removed from the checker's environment, so builds inside the repo copy stay there.
pub const SCRUBBED_ENV: &[&str] = &["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"];

/// What the checker said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckOutcome {
    /// Exit 0.
    pub passed: bool,
    /// Exit code (`None`: killed or timed out).
    pub exit_code: Option<i32>,
    /// Killed after the timeout.
    pub timed_out: bool,
    /// The end of stdout + stderr.
    pub output: String,
}

/// Runs `task`'s checker in `work` on what the agent did (`run.answer` is the final answer).
pub async fn run_check(
    task: &Task,
    work: &Path,
    run: &AgentRun,
    timeout: Duration,
) -> std::io::Result<CheckOutcome> {
    let scratch = TempDir::new("answer")?;
    let answer_path = scratch.path().join("answer.md");
    std::fs::write(&answer_path, &run.answer)?;
    let run_path = scratch.path().join("run.json");
    std::fs::write(&run_path, serde_json::to_string_pretty(run)?)?;
    let lib = task
        .dir
        .parent()
        .map(|root| root.join("lib.sh"))
        .unwrap_or_default();
    let mut cmd = tokio::process::Command::new("bash");
    cmd.arg(task.checker())
        .current_dir(work)
        .env("EVAL_ANSWER", &answer_path)
        .env("EVAL_RUN", &run_path)
        .env("EVAL_ORIGINAL", task.repo())
        .env("EVAL_TASK_DIR", &task.dir)
        .env("EVAL_LIB", lib)
        .env("CARGO_TERM_COLOR", "never")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Its own process group, so a timeout can stop everything it started (cargo, test
    // binaries). Elsewhere, killing the checker itself (`kill_on_drop`) is what we can do.
    #[cfg(unix)]
    cmd.process_group(0);
    for name in SCRUBBED_ENV {
        cmd.env_remove(name);
    }
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(std::io::Error::other("checker output was not piped"));
    };
    let collect = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let (a, b) = tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
        a?;
        b?;
        let status = child.wait().await?;
        out.extend_from_slice(&err);
        Ok::<_, std::io::Error>((status, out))
    };
    let Ok(result) = tokio::time::timeout(timeout, collect).await else {
        #[cfg(unix)]
        if let Some(pid) = pid {
            kill_group(pid);
        }
        #[cfg(not(unix))]
        let _ = pid;
        return Ok(CheckOutcome {
            passed: false,
            exit_code: None,
            timed_out: true,
            output: format!("checker timed out after {}s", timeout.as_secs()),
        });
    };
    let (status, out) = result?;
    Ok(CheckOutcome {
        passed: status.success(),
        exit_code: status.code(),
        timed_out: false,
        output: tail(&String::from_utf8_lossy(&out), MAX_OUTPUT),
    })
}

/// Kills the checker's whole process group (cargo, test binaries, ...).
#[cfg(unix)]
fn kill_group(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// The last `max` bytes of `text` (on a char boundary), marked when cut.
pub fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &text[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_keeps_the_end_on_a_char_boundary() {
        assert_eq!(tail("abc", 5), "abc");
        assert_eq!(tail("abcdef", 3), "…def");
        assert_eq!(tail("aé", 1), "…");
    }
}
