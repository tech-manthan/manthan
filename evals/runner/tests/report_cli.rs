//! `manthan-eval report` (merging runs done in parts, keeping a suite's subset) and the
//! `run` options that need no model.

use std::path::Path;
use std::process::Command;

use manthan_evals::agent::AgentRun;
use manthan_evals::report::{RunReport, SCHEMA_VERSION, Summary, TaskResult};

fn task(name: &str, passed: bool) -> TaskResult {
    TaskResult {
        task: name.to_owned(),
        category: "fix-test".to_owned(),
        language: "python".to_owned(),
        passed,
        agent: AgentRun {
            status: "completed".to_owned(),
            ..AgentRun::default()
        },
        check: None,
    }
}

fn write(path: &Path, run_id: &str, tasks: Vec<TaskResult>) {
    let report = RunReport {
        schema_version: SCHEMA_VERSION,
        run_id: run_id.to_owned(),
        started_at: "2026-12-30T00:00:00Z".to_owned(),
        model: "m".to_owned(),
        provider_kind: "openai-compatible".to_owned(),
        prompt_version: "v2".to_owned(),
        runner_version: "0.0.0".to_owned(),
        label: None,
        commit: None,
        context_window: Some(8192),
        summary: Summary::of(&tasks),
        tasks,
    };
    std::fs::write(path, serde_json::to_string(&report).unwrap()).unwrap();
}

#[test]
fn parts_merge_into_one_report_and_a_baseline() {
    let dir = std::env::temp_dir().join(format!("manthan-eval-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.json"), dir.join("b.json"));
    write(
        &a,
        "a",
        vec![task("py-fix-median", false), task("not-in-suite", true)],
    );
    write(
        &b,
        "b",
        vec![task("py-fix-median", true), task("rust-off-by-one", false)],
    );
    let tasks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tasks");
    let bin = env!("CARGO_BIN_EXE_manthan-eval");

    let out = Command::new(bin)
        .args(["report"])
        .args([&a, &b])
        .arg("--tasks-from")
        .arg(&tasks)
        .arg("--out")
        .arg(dir.join("merged"))
        .args(["--label", "parts", "--baseline", "--baselines-dir"])
        .arg(dir.join("baselines"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("pass rate 1/2 (50%)"), "{stdout}");
    let merged: RunReport =
        serde_json::from_str(&std::fs::read_to_string(dir.join("merged/results.json")).unwrap())
            .unwrap();
    let names: Vec<_> = merged.tasks.iter().map(|t| t.task.as_str()).collect();
    assert_eq!(names, ["py-fix-median", "rust-off-by-one"]);
    assert_eq!(merged.label.as_deref(), Some("parts"));
    let baseline = std::fs::read_to_string(dir.join("baselines/2026-12-30-m-parts.md")).unwrap();
    assert!(baseline.contains("**Pass rate: 1/2 (50%)**"), "{baseline}");
    assert!(baseline.contains("- Context window: 8192 tokens"));

    // Several inputs need somewhere to go.
    let out = Command::new(bin)
        .args(["report"])
        .args([&a, &b])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--out"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn slow_tasks_run_only_when_asked() {
    let tasks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tasks");
    // Port 9 (discard) on loopback: nothing is ever sent, the task list is empty first.
    let out = Command::new(env!("CARGO_BIN_EXE_manthan-eval"))
        .args(["run", "--model", "m", "--base-url", "http://127.0.0.1:9/v1"])
        .arg("--tasks")
        .arg(&tasks)
        .args(["--task", "long-session-two-hours"])
        .env_remove("MANTHAN_EVAL_MODEL")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("skipping 1 slow task(s); --slow runs them"),
        "{stderr}"
    );
    assert!(stderr.contains("no tasks found"), "{stderr}");
}
