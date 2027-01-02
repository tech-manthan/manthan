//! Every checker against known solutions: the untouched repo and each `bad/<variant>` must be
//! rejected, `solution/` accepted. Runs the real toolchains (cargo, python3, node, bash, git).

use std::path::Path;
use std::time::Duration;

use manthan_evals::suite::self_check;
use manthan_evals::task::{Category, load_tasks};

#[cfg_attr(
    windows,
    ignore = "the task checkers are bash scripts; on the Windows runner `bash` is the WSL launcher, with no Linux distribution installed"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_checker_accepts_its_solution_and_rejects_the_rest() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tasks");
    let tasks = load_tasks(&root, &[]).unwrap();
    assert!(tasks.len() >= 100, "the suite has {} tasks", tasks.len());
    for category in Category::ALL {
        assert!(
            tasks.iter().any(|t| t.spec.category == category),
            "no task in category {}",
            category.as_str()
        );
    }
    let results = self_check(&tasks, Duration::from_secs(300), 4)
        .await
        .unwrap();
    let wrong: Vec<String> = results
        .iter()
        .filter(|r| !r.ok())
        .map(|r| format!("{} {}: {}", r.task, r.label, r.outcome.output))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    for task in &tasks {
        let labels: Vec<_> = results.iter().filter(|r| r.task == task.name).collect();
        assert!(
            labels.len() >= 3,
            "{}: needs at least one bad/ variant besides pristine and solution",
            task.name
        );
    }
}
