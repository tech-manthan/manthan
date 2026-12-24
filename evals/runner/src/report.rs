//! Results: one JSON file with everything, and a markdown table for humans and baselines.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::agent::AgentRun;
use crate::check::CheckOutcome;

/// Version of the JSON layout.
pub const SCHEMA_VERSION: u32 = 1;

/// One task's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskResult {
    /// Task id.
    pub task: String,
    /// Category name.
    pub category: String,
    /// Language of the sample repo.
    pub language: String,
    /// Checker verdict.
    pub passed: bool,
    /// The agent run.
    pub agent: AgentRun,
    /// The checker run (`None` when the repo copy could not be made).
    pub check: Option<CheckOutcome>,
}

/// A whole run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunReport {
    /// [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Run id (`<UTC time>-<model>`), also the results directory name.
    pub run_id: String,
    /// UTC start time, RFC 3339.
    pub started_at: String,
    /// Model id.
    pub model: String,
    /// Provider kind (the endpoint URL is not recorded: it may name a private host).
    pub provider_kind: String,
    /// Agent system-prompt version (`manthan_agent_core::prompts::VERSION`).
    pub prompt_version: String,
    /// Runner version.
    pub runner_version: String,
    /// Per task, in task order.
    pub tasks: Vec<TaskResult>,
    /// Totals.
    pub summary: Summary,
}

/// Totals over a run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    /// Tasks run.
    pub total: u64,
    /// Tasks solved.
    pub passed: u64,
    /// `passed / total`, in percent, one decimal.
    pub pass_rate_percent: f64,
    /// Prompt tokens (excluding cache reads).
    pub input_tokens: u64,
    /// Generated tokens.
    pub output_tokens: u64,
    /// Prompt tokens served from cache.
    pub cache_read_tokens: u64,
    /// Agent wall time summed over tasks, in milliseconds.
    pub agent_ms: u64,
    /// Model calls.
    pub model_calls: u64,
    /// Tool calls.
    pub tool_calls: u64,
    /// Tool calls that returned an error.
    pub tool_errors: u64,
    /// Runs that hit the time limit.
    pub timeouts: u64,
}

impl Summary {
    /// Totals of `tasks`.
    pub fn of(tasks: &[TaskResult]) -> Self {
        let mut s = Self::default();
        for t in tasks {
            s.total += 1;
            s.passed += u64::from(t.passed);
            s.input_tokens += t.agent.usage.input_tokens;
            s.output_tokens += t.agent.usage.output_tokens;
            s.cache_read_tokens += t.agent.usage.cache_read_tokens;
            s.agent_ms += t.agent.duration_ms;
            s.model_calls += t.agent.model_calls;
            s.tool_calls += t.agent.tool_calls;
            s.tool_errors += t.agent.tool_errors;
            s.timeouts += u64::from(t.agent.status == "timeout");
        }
        s.pass_rate_percent = percent(s.passed, s.total);
        s
    }
}

#[allow(clippy::cast_precision_loss)] // task counts are tiny
fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        return 0.0;
    }
    (part as f64 * 1000.0 / whole as f64).round() / 10.0
}

#[allow(clippy::cast_precision_loss)]
fn secs(ms: u64) -> String {
    format!("{:.1}", ms as f64 / 1000.0)
}

/// Escapes a table cell.
fn cell(text: &str) -> String {
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = one_line.chars().take(80).collect();
    if one_line.chars().count() > 80 {
        short.push('…');
    }
    short.replace('|', "\\|")
}

/// Why a task failed, in a few words.
fn note(t: &TaskResult) -> String {
    if t.passed {
        return String::new();
    }
    if t.agent.status != "completed" {
        let why = t.agent.error.as_deref().unwrap_or("");
        return cell(&format!("agent {}: {why}", t.agent.status));
    }
    match &t.check {
        Some(c) if c.timed_out => "checker timed out".to_owned(),
        Some(c) => {
            let last = c
                .output
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("checker failed");
            cell(last)
        }
        None => "not checked".to_owned(),
    }
}

/// The markdown report.
pub fn markdown(report: &RunReport) -> String {
    let s = &report.summary;
    let mut out = String::new();
    let _ = writeln!(out, "# Eval run `{}`\n", report.run_id);
    let _ = writeln!(
        out,
        "- Model: `{}` ({})",
        report.model, report.provider_kind
    );
    let _ = writeln!(out, "- Started: {} (UTC)", report.started_at);
    let _ = writeln!(
        out,
        "- Agent prompts: `{}`; runner {}",
        report.prompt_version, report.runner_version
    );
    let _ = writeln!(
        out,
        "- **Pass rate: {}/{} ({}%)**",
        s.passed, s.total, s.pass_rate_percent
    );
    let _ = writeln!(
        out,
        "- Tokens: {} in, {} out, {} cached; model calls: {}",
        s.input_tokens, s.output_tokens, s.cache_read_tokens, s.model_calls
    );
    let _ = writeln!(
        out,
        "- Time (agent): {} s; tool calls: {}, tool-call errors: {}; timeouts: {}\n",
        secs(s.agent_ms),
        s.tool_calls,
        s.tool_errors,
        s.timeouts
    );
    out.push_str(
        "| Task | Category | Lang | Result | Time (s) | Tokens in | Tokens out | Model calls | Tool calls | Tool errors | Note |\n",
    );
    out.push_str("|---|---|---|---|---:|---:|---:|---:|---:|---:|---|\n");
    for t in &report.tasks {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            t.task,
            t.category,
            t.language,
            if t.passed { "pass" } else { "FAIL" },
            secs(t.agent.duration_ms),
            t.agent.usage.input_tokens,
            t.agent.usage.output_tokens,
            t.agent.model_calls,
            t.agent.tool_calls,
            t.agent.tool_errors,
            note(t)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use manthan_agent_protocol::Usage;

    fn result(task: &str, passed: bool, status: &str) -> TaskResult {
        TaskResult {
            task: task.to_owned(),
            category: "fix-test".to_owned(),
            language: "rust".to_owned(),
            passed,
            agent: AgentRun {
                status: status.to_owned(),
                duration_ms: 1500,
                usage: Usage {
                    input_tokens: 100,
                    output_tokens: 10,
                    ..Usage::default()
                },
                model_calls: 2,
                tool_calls: 3,
                tool_errors: u64::from(!passed),
                ..AgentRun::default()
            },
            check: Some(CheckOutcome {
                passed,
                exit_code: Some(i32::from(!passed)),
                timed_out: false,
                output: if passed {
                    String::new()
                } else {
                    "test a ... FAILED\nexpected 10 | got 6\n".to_owned()
                },
            }),
        }
    }

    #[test]
    fn summary_and_table() {
        let tasks = vec![
            result("a", true, "completed"),
            result("b", false, "completed"),
            result("c", false, "timeout"),
        ];
        let report = RunReport {
            schema_version: SCHEMA_VERSION,
            run_id: "20261224T000000Z-m".to_owned(),
            started_at: "2026-12-24T00:00:00Z".to_owned(),
            model: "m".to_owned(),
            provider_kind: "openai-compatible".to_owned(),
            prompt_version: "v1".to_owned(),
            runner_version: "0.0.0".to_owned(),
            summary: Summary::of(&tasks),
            tasks,
        };
        let s = &report.summary;
        assert_eq!((s.total, s.passed, s.timeouts), (3, 1, 1));
        assert!((s.pass_rate_percent - 33.3).abs() < 1e-9);
        assert_eq!((s.input_tokens, s.tool_calls, s.tool_errors), (300, 9, 2));
        let md = markdown(&report);
        assert!(md.contains("**Pass rate: 1/3 (33.3%)**"), "{md}");
        assert!(md.contains("| a | fix-test | rust | pass | 1.5 | 100 | 10 | 2 | 3 | 0 |  |"));
        assert!(md.contains("| b | fix-test | rust | FAIL |"));
        assert!(md.contains("expected 10 \\| got 6"), "pipes escaped: {md}");
        assert!(md.contains("agent timeout"));
        let json = serde_json::to_string(&report).unwrap();
        let back: RunReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back, report);
    }
}
