//! `manthan-eval`: runs the eval suite against a model, or checks the checkers.
//!
//! See `evals/README.md`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use manthan_evals::agent::ProviderSettings;
use manthan_evals::report::{RunReport, merge, retain_tasks};
use manthan_evals::suite::{RunOptions, run_suite, self_check, write_markdown};
use manthan_evals::task::load_tasks;
use manthan_providers::{Credentials, ProviderKind};

#[derive(Parser)]
#[command(name = "manthan-eval", about = "Manthan agent eval suite", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    /// Any OpenAI-compatible endpoint (llama-server, vLLM, Ollama, ...).
    OpenaiCompatible,
    /// Manthan Server (OpenAI format; capabilities from `/v1/models`).
    ManthanServer,
    /// OpenAI.
    Openai,
    /// Anthropic Messages API.
    Anthropic,
}

impl From<Kind> for ProviderKind {
    fn from(k: Kind) -> Self {
        match k {
            Kind::OpenaiCompatible => Self::OpenaiCompatible,
            Kind::ManthanServer => Self::ManthanServer,
            Kind::Openai => Self::Openai,
            Kind::Anthropic => Self::Anthropic,
        }
    }
}

#[derive(clap::Args)]
struct TaskArgs {
    /// Task suite directory.
    #[arg(long, default_value = "evals/tasks")]
    tasks: PathBuf,
    /// Only tasks whose name contains this (repeatable).
    #[arg(long = "task", value_name = "SUBSTRING")]
    filters: Vec<String>,
}

#[derive(clap::Args)]
struct RunArgs {
    /// Model id as the endpoint names it.
    #[arg(long, env = "MANTHAN_EVAL_MODEL")]
    model: String,
    /// API base URL, e.g. `<server>/v1`.
    #[arg(long, env = "MANTHAN_EVAL_BASE_URL")]
    base_url: url::Url,
    /// Wire protocol of the endpoint.
    #[arg(
        long,
        env = "MANTHAN_EVAL_PROVIDER_KIND",
        value_enum,
        default_value = "openai-compatible"
    )]
    provider_kind: Kind,
    /// Name of the environment variable holding the API key (the key itself is never
    /// passed on the command line). Omit for an endpoint without auth.
    #[arg(long, env = "MANTHAN_EVAL_API_KEY_ENV", value_name = "VAR")]
    api_key_env: Option<String>,
    /// Context window of the model, for endpoints that do not report it.
    #[arg(long, env = "MANTHAN_EVAL_CONTEXT_WINDOW")]
    context_window: Option<u64>,
    /// Output-token cap per model call.
    #[arg(long)]
    max_output_tokens: Option<u64>,
    #[command(flatten)]
    tasks: TaskArgs,
    /// Agent time limit per task, in seconds (a task's `timeout_secs` wins).
    #[arg(long, default_value_t = 600)]
    timeout_secs: u64,
    /// Most model calls per task (a task's `max_steps` wins).
    #[arg(long, default_value_t = 40)]
    max_steps: u32,
    /// Checker time limit, in seconds.
    #[arg(long, default_value_t = 300)]
    check_timeout_secs: u64,
    /// Results directory (each run writes `<run id>/` here).
    #[arg(long, default_value = "evals/results")]
    results: PathBuf,
    /// Also write the markdown table as a baseline,
    /// `<baselines-dir>/<date>-<model>[-<label>].md`.
    #[arg(long)]
    baseline: bool,
    /// A word or two naming this run (`v1-prompts`, `tuned`): recorded in the report and
    /// added to the run id and the baseline's file name.
    #[arg(long)]
    label: Option<String>,
    /// Where baselines go.
    #[arg(long, default_value = "evals/baselines")]
    baselines_dir: PathBuf,
    /// Keep each task's repo copy for inspection.
    #[arg(long)]
    keep: bool,
    /// Also run tasks marked `slow` (sessions that take hours).
    #[arg(long)]
    slow: bool,
    /// A TOML file of agent settings (`[context]`, `[agent]`, ...) laid over the defaults for
    /// every task; a task's own `[config]` goes on top.
    #[arg(long, value_name = "FILE")]
    agent_config: Option<PathBuf>,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)] // parsed once
enum Command {
    /// Run the agent on every task against a model and report.
    Run(RunArgs),
    /// Check every checker: the untouched repo and each `bad/` variant must fail, `solution/`
    /// must pass. Needs no model.
    CheckTasks {
        #[command(flatten)]
        tasks: TaskArgs,
        /// Checker time limit, in seconds.
        #[arg(long, default_value_t = 300)]
        check_timeout_secs: u64,
        /// Show why the checker rejected each case.
        #[arg(long)]
        verbose: bool,
        /// Checker cases run at the same time.
        #[arg(long, default_value_t = 4)]
        jobs: usize,
    },
    /// Rewrite `results.md` (and, with `--baseline`, the baseline copy) from a run's
    /// `results.json`, e.g. one written by an older runner.
    Report {
        /// The run's `results.json`; several (runs of one model and prompt version, e.g. a
        /// suite run in parts) are merged, a later run's result replacing an earlier one's.
        #[arg(required = true)]
        results: Vec<PathBuf>,
        /// Keep only tasks that have a directory in this suite (e.g. an older, smaller one).
        #[arg(long, value_name = "DIR")]
        tasks_from: Option<PathBuf>,
        /// Where to write `results.json` and `results.md` (default: next to the only input;
        /// needed with several inputs or `--tasks-from`).
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
        /// Set or replace the run's label.
        #[arg(long)]
        label: Option<String>,
        /// Also write the baseline copy.
        #[arg(long)]
        baseline: bool,
        /// Where baselines go.
        #[arg(long, default_value = "evals/baselines")]
        baselines_dir: PathBuf,
    },
    /// List the tasks.
    List {
        #[command(flatten)]
        tasks: TaskArgs,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(message) => {
            eprintln!("manthan-eval: {message}");
            ExitCode::from(2)
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode, String> {
    match cli.command {
        Command::List { tasks } => {
            for t in load_tasks(&tasks.tasks, &tasks.filters).map_err(|e| e.to_string())? {
                println!(
                    "{:<28} {:<11} {}",
                    t.name,
                    t.spec.category.as_str(),
                    t.spec.language
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::CheckTasks {
            tasks,
            check_timeout_secs,
            verbose,
            jobs,
        } => {
            let list = load_tasks(&tasks.tasks, &tasks.filters).map_err(|e| e.to_string())?;
            if list.is_empty() {
                return Err("no tasks found".to_owned());
            }
            let results = self_check(&list, Duration::from_secs(check_timeout_secs), jobs)
                .await
                .map_err(|e| e.to_string())?;
            let mut bad = 0;
            for r in &results {
                let verdict = if r.outcome.passed {
                    "accepts"
                } else {
                    "rejects"
                };
                if r.ok() {
                    println!("ok    {:<28} {:<22} checker {verdict}", r.task, r.label);
                    if verbose && !r.outcome.passed {
                        let why = r.outcome.output.lines().last().unwrap_or("");
                        println!("        {why}");
                    }
                } else {
                    bad += 1;
                    println!("WRONG {:<28} {:<22} checker {verdict}", r.task, r.label);
                    for line in r.outcome.output.lines() {
                        println!("        {line}");
                    }
                }
            }
            println!("{} tasks, {} cases, {bad} wrong", list.len(), results.len());
            Ok(if bad == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Command::Run(args) => run_suite_cmd(args).await,
        Command::Report {
            results,
            tasks_from,
            out,
            label,
            baseline,
            baselines_dir,
        } => report_cmd(ReportArgs {
            results,
            tasks_from,
            out,
            label,
            baselines: baseline.then_some(baselines_dir),
        }),
    }
}

struct ReportArgs {
    results: Vec<PathBuf>,
    tasks_from: Option<PathBuf>,
    out: Option<PathBuf>,
    label: Option<String>,
    baselines: Option<PathBuf>,
}

fn report_cmd(args: ReportArgs) -> Result<ExitCode, String> {
    let ReportArgs {
        results,
        tasks_from,
        out,
        label,
        baselines,
    } = args;
    let mut reports = Vec::new();
    for path in &results {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let report: RunReport =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        reports.push(report);
    }
    let derived = results.len() > 1 || tasks_from.is_some();
    let mut report = merge(reports)?;
    if let Some(suite) = &tasks_from {
        let names: std::collections::HashSet<String> = load_tasks(suite, &[])
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|t| t.name)
            .collect();
        retain_tasks(&mut report, |t| names.contains(t));
    }
    if label.is_some() {
        report.label = label;
    }
    let dir = match (out, derived) {
        (Some(dir), _) => dir,
        (None, false) => results[0]
            .parent()
            .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf),
        (None, true) => {
            return Err("--out is needed with several results or --tasks-from".to_owned());
        }
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if derived {
        let json = dir.join("results.json");
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(&json, text + "\n").map_err(|e| e.to_string())?;
        println!("results: {}", json.display());
    }
    let (md, base) =
        write_markdown(&report, &dir, baselines.as_deref()).map_err(|e| e.to_string())?;
    println!(
        "pass rate {}/{} ({}%)",
        report.summary.passed, report.summary.total, report.summary.pass_rate_percent
    );
    println!("table:   {}", md.display());
    if let Some(b) = base {
        println!("baseline: {}", b.display());
    }
    Ok(ExitCode::SUCCESS)
}

/// Reads `--agent-config` and checks that it fits the agent's config.
fn read_agent_config(path: &std::path::Path) -> Result<toml::Table, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("--agent-config {}: {e}", path.display()))?;
    let table: toml::Table =
        toml::from_str(&text).map_err(|e| format!("--agent-config {}: {e}", path.display()))?;
    manthan_evals::setup::apply_config(&manthan_agent_core::AgentConfig::default(), &table)
        .map_err(|e| format!("--agent-config {}: {e}", path.display()))?;
    Ok(table)
}

async fn run_suite_cmd(args: RunArgs) -> Result<ExitCode, String> {
    let RunArgs {
        model,
        base_url,
        provider_kind,
        api_key_env,
        context_window,
        max_output_tokens,
        tasks,
        timeout_secs,
        max_steps,
        check_timeout_secs,
        results,
        baseline,
        baselines_dir,
        label,
        keep,
        slow,
        agent_config,
    } = args;
    let agent_config = agent_config
        .map(|path| read_agent_config(&path))
        .transpose()?;
    let mut list = load_tasks(&tasks.tasks, &tasks.filters).map_err(|e| e.to_string())?;
    let before = list.len();
    list.retain(|t| slow || !t.spec.slow);
    if list.len() < before {
        eprintln!(
            "skipping {} slow task(s); --slow runs them",
            before - list.len()
        );
    }
    if list.is_empty() {
        return Err("no tasks found".to_owned());
    }
    let settings = ProviderSettings {
        kind: provider_kind.into(),
        base_url,
        model,
        api_key_env,
        context_window,
        max_output_tokens,
        agent_config,
    };
    let credentials =
        Credentials::from_env(&settings.provider_config()).map_err(|e| e.to_string())?;
    let options = RunOptions {
        default_timeout: Duration::from_secs(timeout_secs),
        default_max_steps: max_steps,
        check_timeout: Duration::from_secs(check_timeout_secs),
        results_dir: results,
        baseline_dir: baseline.then_some(baselines_dir),
        keep_workdirs: keep,
        label,
    };
    let (report, files) = run_suite(&settings, &credentials, &list, &options)
        .await
        .map_err(|e| e.to_string())?;
    let s = &report.summary;
    println!(
        "pass rate {}/{} ({}%), tokens {} in / {} out, tool-call errors {}",
        s.passed, s.total, s.pass_rate_percent, s.input_tokens, s.output_tokens, s.tool_errors
    );
    println!("results: {}", files.json.display());
    println!("table:   {}", files.markdown.display());
    if let Some(b) = files.baseline {
        println!("baseline: {}", b.display());
    }
    Ok(ExitCode::SUCCESS)
}
