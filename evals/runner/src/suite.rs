//! Running the suite against a model, and checking the checkers against reference solutions.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use manthan_providers::Credentials;

use futures::StreamExt as _;

use crate::agent::{AgentRun, ProviderSettings, RunLimits, Session, run_agent};
use crate::check::{CheckOutcome, run_check};
use crate::report::{RunReport, SCHEMA_VERSION, Summary, TaskResult, markdown};
use crate::task::{Solution, Task};
use crate::workdir::{TempDir, apply_solution, copy_tree};

/// Options of `manthan-eval run`.
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// Agent time limit for tasks that set none.
    pub default_timeout: Duration,
    /// Step limit for tasks that set none.
    pub default_max_steps: u32,
    /// Checker time limit.
    pub check_timeout: Duration,
    /// Where `<run id>/` goes.
    pub results_dir: PathBuf,
    /// Also write `<baselines_dir>/<date>-<model>.md`.
    pub baseline_dir: Option<PathBuf>,
    /// Keep the repo copies (paths are printed).
    pub keep_workdirs: bool,
    /// Recorded in the report and the baseline's file name.
    pub label: Option<String>,
}

/// Where a run wrote its files.
#[derive(Debug, Clone)]
pub struct RunFiles {
    /// `results.json`.
    pub json: PathBuf,
    /// `results.md`.
    pub markdown: PathBuf,
    /// The baseline copy, when asked for.
    pub baseline: Option<PathBuf>,
}

/// A file-name-safe form of a model id (`org/model:q4` → `org-model-q4`).
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches(|c| c == '-' || c == '.');
    if out.is_empty() {
        "model".to_owned()
    } else {
        out.to_owned()
    }
}

/// Civil UTC date and time of a Unix time (Howard Hinnant's `civil_from_days`).
pub fn utc_parts(unix_secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = unix_secs.div_euclid(86_400);
    let rem = unix_secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let part = |v: i64| u32::try_from(v).unwrap_or(0);
    (
        year,
        part(month),
        part(day),
        part(rem / 3600),
        part(rem % 3600 / 60),
        part(rem % 60),
    )
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Runs every task against the model and writes `results.json` and `results.md` under
/// `<results_dir>/<run id>/` (plus one `<task>.events.jsonl` per task).
pub async fn run_suite(
    settings: &ProviderSettings,
    credentials: &Credentials,
    tasks: &[Task],
    options: &RunOptions,
) -> std::io::Result<(RunReport, RunFiles)> {
    let (y, mo, d, h, mi, s) = utc_parts(now_secs());
    let label = options.label.as_deref().map(slug);
    let run_id = format!(
        "{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z-{}{}",
        slug(&settings.model),
        label
            .as_deref()
            .map(|l| format!("-{l}"))
            .unwrap_or_default()
    );
    let commit = suite_commit(tasks.first().map(Task::suite_dir).as_deref()).await;
    let dir = options.results_dir.join(&run_id);
    std::fs::create_dir_all(&dir)?;
    let mut results = Vec::new();
    for (n, task) in tasks.iter().enumerate() {
        eprintln!("[{}/{}] {} ...", n + 1, tasks.len(), task.name);
        let result = run_one(settings, credentials, task, options, &dir).await;
        eprintln!(
            "[{}/{}] {}: {} ({}, {:.1}s, {} tool calls, {} errors)",
            n + 1,
            tasks.len(),
            task.name,
            if result.passed { "pass" } else { "FAIL" },
            result.agent.status,
            Duration::from_millis(result.agent.duration_ms).as_secs_f64(),
            result.agent.tool_calls,
            result.agent.tool_errors,
        );
        results.push(result);
    }
    let report = RunReport {
        schema_version: SCHEMA_VERSION,
        run_id,
        started_at: format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z"),
        model: settings.model.clone(),
        provider_kind: serde_json::to_value(settings.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
        prompt_version: manthan_agent_core::prompts::VERSION.to_owned(),
        runner_version: env!("CARGO_PKG_VERSION").to_owned(),
        label: options.label.clone(),
        commit,
        context_window: settings.context_window,
        summary: Summary::of(&results),
        tasks: results,
    };
    let json = dir.join("results.json");
    std::fs::write(&json, serde_json::to_string_pretty(&report)? + "\n")?;
    let (md_path, baseline) = write_markdown(&report, &dir, options.baseline_dir.as_deref())?;
    Ok((
        report,
        RunFiles {
            json,
            markdown: md_path,
            baseline,
        },
    ))
}

/// The baseline's file name: `<date>-<model>[-<label>].md`, the date from the run id.
pub fn baseline_name(report: &RunReport) -> String {
    let date = report.started_at.get(..10).unwrap_or("undated");
    let mut name = format!("{date}-{}", slug(&report.model));
    if let Some(label) = &report.label {
        name.push('-');
        name.push_str(&slug(label));
    }
    name + ".md"
}

/// Writes `results.md` into `dir` and, when asked, the baseline copy into `baselines`.
pub fn write_markdown(
    report: &RunReport,
    dir: &Path,
    baselines: Option<&Path>,
) -> std::io::Result<(PathBuf, Option<PathBuf>)> {
    let md = markdown(report);
    let md_path = dir.join("results.md");
    std::fs::write(&md_path, &md)?;
    let baseline = match baselines {
        Some(base) => {
            std::fs::create_dir_all(base)?;
            let path = base.join(baseline_name(report));
            std::fs::write(&path, &md)?;
            Some(path)
        }
        None => None,
    };
    Ok((md_path, baseline))
}

/// Short commit hash of the git checkout holding `dir`, with `-dirty` when it has
/// uncommitted changes; `None` outside git or without git.
pub async fn suite_commit(dir: Option<&Path>) -> Option<String> {
    let dir = dir?;
    let git = |args: &'static [&'static str]| {
        let mut c = tokio::process::Command::new("git");
        c.arg("-C").arg(dir).args(args).kill_on_drop(true);
        c.stdin(std::process::Stdio::null());
        c
    };
    let head = git(&["rev-parse", "--short", "HEAD"]).output().await.ok()?;
    if !head.status.success() {
        return None;
    }
    let hash = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    if hash.is_empty() {
        return None;
    }
    let status = git(&["status", "--porcelain", "--", "."])
        .output()
        .await
        .ok()?;
    let dirty = !status.status.success() || !status.stdout.is_empty();
    Some(if dirty { format!("{hash}-dirty") } else { hash })
}

async fn run_one(
    settings: &ProviderSettings,
    credentials: &Credentials,
    task: &Task,
    options: &RunOptions,
    results: &Path,
) -> TaskResult {
    let base = |agent: AgentRun, check: Option<CheckOutcome>| TaskResult {
        task: task.name.clone(),
        category: task.spec.category.as_str().to_owned(),
        language: task.spec.language.clone(),
        passed: check.as_ref().is_some_and(|c| c.passed),
        agent,
        check,
    };
    let fail = |message: String| {
        base(
            AgentRun {
                status: "error".to_owned(),
                error: Some(message),
                ..AgentRun::default()
            },
            None,
        )
    };
    let mut work = match TempDir::new(&task.name) {
        Ok(w) => w,
        Err(e) => return fail(format!("temp dir: {e}")),
    };
    if let Err(e) = copy_tree(&task.repo(), work.path()) {
        return fail(format!("copying the repo: {e}"));
    }
    let limits = RunLimits {
        timeout: task
            .spec
            .timeout_secs
            .map_or(options.default_timeout, Duration::from_secs),
        max_steps: task.spec.max_steps.unwrap_or(options.default_max_steps),
    };
    let log = results.join(format!("{}.events.jsonl", task.name));
    let agent = run_agent(
        settings,
        credentials,
        work.path(),
        &Session::of(task),
        limits,
        Some(log),
    )
    .await;
    let check = match run_check(task, work.path(), &agent, options.check_timeout).await {
        Ok(c) => c,
        Err(e) => CheckOutcome {
            passed: false,
            exit_code: None,
            timed_out: false,
            output: format!("could not run the checker: {e}"),
        },
    };
    if options.keep_workdirs {
        work.keep();
        eprintln!("  kept {}", work.path().display());
    }
    base(agent, Some(check))
}

/// One checker verdict on a reference solution.
#[derive(Debug, Clone)]
pub struct SelfCheck {
    /// Task id.
    pub task: String,
    /// `pristine`, `solution` or `bad/<variant>`.
    pub label: String,
    /// Should the checker accept it?
    pub expect_pass: bool,
    /// What it said.
    pub outcome: CheckOutcome,
}

impl SelfCheck {
    /// The checker gave the expected verdict.
    pub fn ok(&self) -> bool {
        self.outcome.passed == self.expect_pass
    }
}

/// Runs each task's checker on the untouched repo (must fail), on `solution/` (must pass)
/// and on every `bad/<variant>` (must fail), `jobs` cases at a time. No model involved.
/// Results come in task order.
pub async fn self_check(
    tasks: &[Task],
    timeout: Duration,
    jobs: usize,
) -> std::io::Result<Vec<SelfCheck>> {
    let mut cases: Vec<(&Task, String, Option<Solution>, bool)> = Vec::new();
    for task in tasks {
        cases.push((task, "pristine".to_owned(), None, false));
        cases.push((task, "solution".to_owned(), Some(task.solution()), true));
        for bad in task
            .bad_solutions()
            .map_err(|e| std::io::Error::other(e.to_string()))?
        {
            cases.push((task, bad.label.clone(), Some(bad), false));
        }
    }
    futures::stream::iter(cases)
        .map(|(task, label, solution, expect_pass)| async move {
            let work = TempDir::new(&task.name)?;
            copy_tree(&task.repo(), work.path())?;
            let run = match &solution {
                Some(s) => solution_run(s, work.path())?,
                None => AgentRun {
                    status: "completed".to_owned(),
                    ..AgentRun::default()
                },
            };
            let outcome = run_check(task, work.path(), &run, timeout).await?;
            Ok(SelfCheck {
                task: task.name.clone(),
                label,
                expect_pass,
                outcome,
            })
        })
        .buffered(jobs.max(1))
        .collect::<Vec<std::io::Result<SelfCheck>>>()
        .await
        .into_iter()
        .collect()
}

/// Lays `solution` over the copy and returns the run a checker sees: its `run.json` (or an
/// empty completed run) with its `answer.md` as the answer.
fn solution_run(solution: &Solution, work: &Path) -> std::io::Result<AgentRun> {
    let answer = apply_solution(solution, work)?;
    let mut run = match &solution.run {
        Some(path) => serde_json::from_str(&std::fs::read_to_string(path)?)
            .map_err(|e| std::io::Error::other(format!("{}: {e}", path.display())))?,
        None => AgentRun {
            status: "completed".to_owned(),
            ..AgentRun::default()
        },
    };
    run.answer = answer;
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_parts_match_known_dates() {
        let cases = [
            (0, (1970, 1, 1, 0, 0, 0)),
            (951_782_400, (2000, 2, 29, 0, 0, 0)),
            (1_798_156_799, (2026, 12, 24, 23, 59, 59)),
            (-1, (1969, 12, 31, 23, 59, 59)),
        ];
        for (secs, want) in cases {
            assert_eq!(utc_parts(secs), want, "{secs}");
        }
    }

    #[test]
    fn baseline_names_carry_the_date_model_and_label() {
        let mut report = RunReport {
            schema_version: SCHEMA_VERSION,
            run_id: "r".to_owned(),
            started_at: "2026-12-30T01:02:03Z".to_owned(),
            model: "org/qwen3:4b".to_owned(),
            provider_kind: String::new(),
            prompt_version: "v1".to_owned(),
            runner_version: String::new(),
            label: None,
            commit: None,
            context_window: None,
            tasks: Vec::new(),
            summary: Summary::default(),
        };
        assert_eq!(baseline_name(&report), "2026-12-30-org-qwen3-4b.md");
        report.label = Some("v1 prompts".to_owned());
        assert_eq!(
            baseline_name(&report),
            "2026-12-30-org-qwen3-4b-v1-prompts.md"
        );
    }

    #[tokio::test]
    async fn the_suite_commit_is_found_and_marked_dirty() {
        let dir = std::env::temp_dir().join(format!("manthan-eval-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(suite_commit(Some(&dir)).await, None, "not a git checkout");
        assert_eq!(suite_commit(None).await, None);
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(dir.join("a"), "1").unwrap();
        git(&["add", "a"]);
        git(&["commit", "-q", "-m", "a"]);
        let clean = suite_commit(Some(&dir)).await.unwrap();
        assert!(clean.len() >= 7 && !clean.ends_with("-dirty"), "{clean}");
        std::fs::write(dir.join("a"), "2").unwrap();
        assert_eq!(
            suite_commit(Some(&dir)).await,
            Some(format!("{clean}-dirty"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slugs_are_file_name_safe() {
        let cases = [
            ("qwen3-4b", "qwen3-4b"),
            ("org/Model:Q4_K_M", "org-Model-Q4_K_M"),
            ("a  b//c", "a-b-c"),
            ("../x", "x"),
            ("..", "model"),
        ];
        for (input, want) in cases {
            assert_eq!(slug(input), want);
        }
    }
}
