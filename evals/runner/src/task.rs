//! The task suite: `evals/tasks/<name>/task.toml` plus the sample repo, the checker and the
//! reference solutions next to it.
//!
//! ```text
//! tasks/<name>/
//!   task.toml        prompt, category, language, limits
//!   repo/            the sample repo; each run gets a fresh copy
//!   check.sh         exit 0 = solved (run in the copy, see `check`)
//!   solution/        a known-good solution: `files/` laid over the repo, `answer.md` as reply
//!   bad/<variant>/   known-bad solutions, same layout; the checker must reject each
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What kind of work a task asks for (for grouping in the report).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// Make a failing test pass without touching the test.
    FixTest,
    /// Make code compile.
    FixBuild,
    /// Rename a symbol across files.
    Rename,
    /// Add a command-line flag.
    AddFlag,
    /// Fill in a stub so its tests pass.
    Implement,
    /// Write tests that catch broken implementations.
    WriteTest,
    /// Find and explain a bug without editing.
    Explain,
    /// Answer a question about the repo.
    Inspect,
    /// Create or change a config file.
    Config,
}

impl Category {
    /// The kebab-case name used in `task.toml` and reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FixTest => "fix-test",
            Self::FixBuild => "fix-build",
            Self::Rename => "rename",
            Self::AddFlag => "add-flag",
            Self::Implement => "implement",
            Self::WriteTest => "write-test",
            Self::Explain => "explain",
            Self::Inspect => "inspect",
            Self::Config => "config",
        }
    }
}

/// `task.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFile {
    /// What the agent is told (the whole user message).
    pub prompt: String,
    /// Kind of work.
    pub category: Category,
    /// Main language of the sample repo (`rust`, `python`, `javascript`, `shell`, ...).
    pub language: String,
    /// Wall-clock limit for the agent, in seconds (the checker has its own).
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// Most model calls for this task.
    #[serde(default)]
    pub max_steps: Option<u32>,
}

/// A loaded task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Directory name, the task's id.
    pub name: String,
    /// The task directory.
    pub dir: PathBuf,
    /// Parsed `task.toml`.
    pub spec: TaskFile,
}

impl Task {
    /// The pristine sample repo.
    pub fn repo(&self) -> PathBuf {
        self.dir.join("repo")
    }

    /// The checker script.
    pub fn checker(&self) -> PathBuf {
        self.dir.join("check.sh")
    }

    /// The known-good solution.
    pub fn solution(&self) -> Solution {
        Solution::at(&self.dir.join("solution"), "solution")
    }

    /// The known-bad solutions, by variant name.
    pub fn bad_solutions(&self) -> Result<Vec<Solution>, TaskError> {
        let dir = self.dir.join("bad");
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in read_dir_sorted(&dir)? {
            if entry.is_dir() {
                let name = file_name(&entry);
                out.push(Solution::at(&entry, &format!("bad/{name}")));
            }
        }
        Ok(out)
    }
}

/// A reference solution: files to lay over the repo copy and the agent's final answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Solution {
    /// `solution` or `bad/<variant>`.
    pub label: String,
    /// `files/`, laid over the copy when present.
    pub files: Option<PathBuf>,
    /// `answer.md`, used as the final answer when present (else an empty answer).
    pub answer: Option<PathBuf>,
    /// `delete.txt`: repo-relative paths removed from the copy, one per line.
    pub delete: Option<PathBuf>,
}

impl Solution {
    fn at(dir: &Path, label: &str) -> Self {
        let some = |p: PathBuf| p.exists().then_some(p);
        Self {
            label: label.to_owned(),
            files: some(dir.join("files")),
            answer: some(dir.join("answer.md")),
            delete: some(dir.join("delete.txt")),
        }
    }
}

/// Loading problems.
#[derive(Debug, thiserror::Error)]
pub enum TaskError {
    /// File system.
    #[error("{path}: {source}")]
    Io {
        /// Path.
        path: PathBuf,
        /// Cause.
        source: std::io::Error,
    },
    /// Bad `task.toml`.
    #[error("{path}: {message}")]
    Invalid {
        /// Path.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> TaskError + '_ {
    move |source| TaskError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_dir_sorted(dir: &Path) -> Result<Vec<PathBuf>, TaskError> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io(dir))? {
        entries.push(entry.map_err(io(dir))?.path());
    }
    entries.sort();
    Ok(entries)
}

/// Parses one `task.toml` and checks the task directory has a repo and a checker.
pub fn load_task(dir: &Path) -> Result<Task, TaskError> {
    let path = dir.join("task.toml");
    let text = std::fs::read_to_string(&path).map_err(io(&path))?;
    let spec: TaskFile = toml::from_str(&text).map_err(|e| TaskError::Invalid {
        path: path.clone(),
        message: e.message().to_owned(),
    })?;
    let invalid = |message: &str| TaskError::Invalid {
        path: path.clone(),
        message: message.to_owned(),
    };
    if spec.prompt.trim().is_empty() {
        return Err(invalid("`prompt` is empty"));
    }
    if spec.timeout_secs == Some(0) || spec.max_steps == Some(0) {
        return Err(invalid("`timeout_secs` and `max_steps` must be positive"));
    }
    if !dir.join("repo").is_dir() {
        return Err(invalid("no `repo/` directory next to task.toml"));
    }
    if !dir.join("check.sh").is_file() {
        return Err(invalid("no `check.sh` next to task.toml"));
    }
    Ok(Task {
        name: file_name(dir),
        dir: dir.to_path_buf(),
        spec,
    })
}

/// Every task under `root` (directories holding a `task.toml`), sorted by name, keeping those
/// whose name contains one of `filters` (all when `filters` is empty). Paths are made absolute,
/// since checkers run in the repo copy.
pub fn load_tasks(root: &Path, filters: &[String]) -> Result<Vec<Task>, TaskError> {
    let root = std::fs::canonicalize(root).map_err(io(root))?;
    let mut tasks = Vec::new();
    for entry in read_dir_sorted(&root)? {
        if !entry.join("task.toml").is_file() {
            continue;
        }
        let task = load_task(&entry)?;
        if filters.is_empty() || filters.iter().any(|f| task.name.contains(f.as_str())) {
            tasks.push(task);
        }
    }
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<TaskFile, String> {
        toml::from_str(text).map_err(|e| e.message().to_owned())
    }

    #[test]
    fn task_files_parse_or_fail_as_expected() {
        let cases: &[(&str, bool)] = &[
            (
                "prompt = \"x\"\ncategory = \"fix-test\"\nlanguage = \"rust\"",
                true,
            ),
            (
                "prompt = \"x\"\ncategory = \"explain\"\nlanguage = \"py\"\ntimeout_secs = 5\nmax_steps = 3",
                true,
            ),
            (
                "prompt = \"x\"\ncategory = \"nope\"\nlanguage = \"rust\"",
                false,
            ),
            ("prompt = \"x\"\nlanguage = \"rust\"", false),
            (
                "prompt = \"x\"\ncategory = \"rename\"\nlanguage = \"rust\"\nextra = 1",
                false,
            ),
        ];
        for (text, ok) in cases {
            assert_eq!(parse(text).is_ok(), *ok, "{text}");
        }
    }

    #[test]
    fn every_category_name_round_trips() {
        for c in [
            Category::FixTest,
            Category::FixBuild,
            Category::Rename,
            Category::AddFlag,
            Category::Implement,
            Category::WriteTest,
            Category::Explain,
            Category::Inspect,
            Category::Config,
        ] {
            let text = format!(
                "prompt = \"x\"\ncategory = \"{}\"\nlanguage = \"x\"",
                c.as_str()
            );
            assert_eq!(parse(&text).unwrap().category, c);
        }
    }
}
