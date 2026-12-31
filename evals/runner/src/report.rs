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
    /// What this run is, in a word or two (`v1-prompts`, `tuned`), also in the baseline's
    /// file name so runs of one day do not overwrite each other.
    #[serde(default)]
    pub label: Option<String>,
    /// Git commit of the suite (short hash, `-dirty` when the tree had changes).
    #[serde(default)]
    pub commit: Option<String>,
    /// Context window the run gave the model, when set on the command line.
    #[serde(default)]
    pub context_window: Option<u64>,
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

/// One report from several runs of the same model and prompt version (a suite run in parts):
/// the first run's details, every task (a later run's result replaces an earlier one's), in
/// name order, with the totals recomputed. Runs of different models or prompts are refused.
pub fn merge(reports: Vec<RunReport>) -> Result<RunReport, String> {
    let mut reports = reports.into_iter();
    let mut merged = reports.next().ok_or("no report to merge")?;
    for r in reports {
        if (&r.model, &r.prompt_version) != (&merged.model, &merged.prompt_version) {
            return Err(format!(
                "{} ran {} with prompts {}; {} ran {} with prompts {}",
                r.run_id,
                r.model,
                r.prompt_version,
                merged.run_id,
                merged.model,
                merged.prompt_version
            ));
        }
        if r.commit != merged.commit {
            merged.commit = match (merged.commit.take(), r.commit) {
                (Some(a), Some(b)) => Some(format!("{a}, {b}")),
                (a, b) => a.or(b),
            };
        }
        merged.run_id = format!("{}+{}", merged.run_id, r.run_id);
        for t in r.tasks {
            merged.tasks.retain(|old| old.task != t.task);
            merged.tasks.push(t);
        }
    }
    merged.tasks.sort_by(|a, b| a.task.cmp(&b.task));
    merged.summary = Summary::of(&merged.tasks);
    Ok(merged)
}

/// Keeps only the tasks `keep` accepts, with the totals recomputed.
pub fn retain_tasks(report: &mut RunReport, keep: impl Fn(&str) -> bool) {
    report.tasks.retain(|t| keep(&t.task));
    report.summary = Summary::of(&report.tasks);
}

/// Passed and total per category, in the order categories first appear.
pub fn by_category(tasks: &[TaskResult]) -> Vec<(String, u64, u64)> {
    let mut rows: Vec<(String, u64, u64)> = Vec::new();
    for t in tasks {
        let i = rows
            .iter()
            .position(|(c, _, _)| *c == t.category)
            .unwrap_or_else(|| {
                rows.push((t.category.clone(), 0, 0));
                rows.len() - 1
            });
        rows[i].1 += u64::from(t.passed);
        rows[i].2 += 1;
    }
    rows
}

/// The markdown report.
pub fn markdown(report: &RunReport) -> String {
    let s = &report.summary;
    let mut out = String::new();
    let _ = writeln!(out, "# Eval run `{}`\n", report.run_id);
    if let Some(label) = &report.label {
        let _ = writeln!(out, "- Label: `{label}`");
    }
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
    if let Some(commit) = &report.commit {
        let _ = writeln!(out, "- Suite commit: `{commit}`");
    }
    if let Some(window) = report.context_window {
        let _ = writeln!(out, "- Context window: {window} tokens");
    }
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
    let categories = by_category(&report.tasks);
    if categories.len() > 1 {
        out.push_str("| Category | Passed |\n|---|---:|\n");
        for (category, passed, total) in &categories {
            let _ = writeln!(out, "| {category} | {passed}/{total} |");
        }
        out.push('\n');
    }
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
            label: Some("tuned".to_owned()),
            commit: Some("abc1234".to_owned()),
            context_window: Some(8192),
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
        assert!(md.contains("- Label: `tuned`") && md.contains("- Suite commit: `abc1234`"));
        assert!(md.contains("- Context window: 8192 tokens"));
        assert!(
            !md.contains("| Category | Passed |"),
            "one category needs no table: {md}"
        );
        let json = serde_json::to_string(&report).unwrap();
        let back: RunReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back, report);
    }

    fn report_of(run_id: &str, model: &str, tasks: Vec<TaskResult>) -> RunReport {
        RunReport {
            schema_version: SCHEMA_VERSION,
            run_id: run_id.to_owned(),
            started_at: "2026-12-30T00:00:00Z".to_owned(),
            model: model.to_owned(),
            provider_kind: String::new(),
            prompt_version: "v2".to_owned(),
            runner_version: String::new(),
            label: None,
            commit: Some(format!("c-{run_id}")),
            context_window: None,
            summary: Summary::of(&tasks),
            tasks,
        }
    }

    #[test]
    fn runs_in_parts_merge_and_subsets_recount() {
        let a = report_of(
            "a",
            "m",
            vec![
                result("y", false, "completed"),
                result("x", true, "completed"),
            ],
        );
        let b = report_of(
            "b",
            "m",
            vec![
                result("y", true, "completed"),
                result("z", false, "timeout"),
            ],
        );
        let mut merged = merge(vec![a.clone(), b]).unwrap();
        let names: Vec<_> = merged.tasks.iter().map(|t| t.task.as_str()).collect();
        assert_eq!(names, ["x", "y", "z"]);
        assert!(merged.tasks[1].passed, "the later run's result wins");
        assert_eq!((merged.summary.passed, merged.summary.total), (2, 3));
        assert_eq!(merged.summary.timeouts, 1);
        assert_eq!(merged.run_id, "a+b");
        assert_eq!(merged.commit.as_deref(), Some("c-a, c-b"));
        retain_tasks(&mut merged, |t| t != "z");
        assert_eq!((merged.summary.passed, merged.summary.total), (2, 2));

        let other = report_of("c", "other", Vec::new());
        assert!(merge(vec![a.clone(), other]).unwrap_err().contains("other"));
        assert!(merge(Vec::new()).is_err());
        assert_eq!(merge(vec![a.clone()]).unwrap().summary, a.summary);
    }

    #[test]
    fn categories_are_counted_in_order_and_old_reports_still_load() {
        let mut tasks = vec![
            result("a", true, "completed"),
            result("b", false, "completed"),
            result("c", true, "completed"),
        ];
        tasks[1].category = "mcp".to_owned();
        assert_eq!(
            by_category(&tasks),
            vec![("fix-test".to_owned(), 2, 2), ("mcp".to_owned(), 0, 1)]
        );
        // A report written before labels, commits and windows were recorded.
        let old = r#"{"schema_version":1,"run_id":"r","started_at":"t","model":"m",
            "provider_kind":"openai-compatible","prompt_version":"v1","runner_version":"0.0.0",
            "tasks":[],"summary":{"total":0,"passed":0,"pass_rate_percent":0.0,
            "input_tokens":0,"output_tokens":0,"cache_read_tokens":0,"agent_ms":0,
            "model_calls":0,"tool_calls":0,"tool_errors":0,"timeouts":0}}"#;
        let report: RunReport = serde_json::from_str(old).unwrap();
        assert_eq!(
            (
                report.label.clone(),
                report.commit.clone(),
                report.context_window
            ),
            (None, None, None)
        );
        let mut report = report;
        report.summary = Summary::of(&tasks);
        report.tasks = tasks;
        let md = markdown(&report);
        assert!(md.contains("| fix-test | 2/2 |\n| mcp | 0/1 |"), "{md}");
    }
}
