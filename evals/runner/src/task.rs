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
//!   home/            optional: files laid over the throwaway Manthan home (settings.json,
//!                    mcp.json, skills/, ...), placeholders filled (see [`Placeholders`])
//! ```

use std::path::{Path, PathBuf};

use manthan_agent_protocol::RewindScope;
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
    /// Change code across several files without changing what it does.
    Refactor,
    /// Find things across many files (many tool calls).
    Search,
    /// Several turns in one session, long enough to need compaction.
    LongSession,
    /// Use the tools of an MCP server.
    Mcp,
    /// Work with hooks that check or change what the agent does.
    Hooks,
    /// Find and follow a skill.
    Skills,
    /// Read media files (documents, sheets, slides, notebooks, PDFs, audio).
    Media,
    /// Several turns with a rewind to a checkpoint in between.
    Rewind,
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
            Self::Refactor => "refactor",
            Self::Search => "search",
            Self::LongSession => "long-session",
            Self::Mcp => "mcp",
            Self::Hooks => "hooks",
            Self::Skills => "skills",
            Self::Media => "media",
            Self::Rewind => "rewind",
        }
    }

    /// Every category, in report order.
    pub const ALL: [Self; 17] = [
        Self::FixTest,
        Self::FixBuild,
        Self::Rename,
        Self::AddFlag,
        Self::Implement,
        Self::WriteTest,
        Self::Explain,
        Self::Inspect,
        Self::Config,
        Self::Refactor,
        Self::Search,
        Self::LongSession,
        Self::Mcp,
        Self::Hooks,
        Self::Skills,
        Self::Media,
        Self::Rewind,
    ];
}

/// One later step of a session, after the first `prompt` (`[[turns]]` in `task.toml`).
/// Exactly one of the fields is set.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnFile {
    /// Send another message.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Restore a checkpoint, as `/rewind` does.
    #[serde(default)]
    pub rewind: Option<RewindFile>,
}

/// `rewind = { turn = 1, scope = "files", before = false }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RewindFile {
    /// The message turn (1 = the first `prompt`) whose checkpoint is restored.
    pub turn: u32,
    /// Files, conversation or both (default both).
    #[serde(default = "both")]
    pub scope: RewindScope,
    /// Restore the state before that turn instead of after it.
    #[serde(default)]
    pub before: bool,
}

fn both() -> RewindScope {
    RewindScope::Both
}

/// One step of a task's session, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A user message (a turn).
    Prompt(String),
    /// A rewind to the checkpoint of message turn `turn` (1-based).
    Rewind {
        /// Message turn.
        turn: u32,
        /// What to restore.
        scope: RewindScope,
        /// Before the turn instead of after it.
        before: bool,
    },
}

/// `task.toml`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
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
    /// Most model calls for this task (per turn).
    #[serde(default)]
    pub max_steps: Option<u32>,
    /// The model's context window for this task, when smaller than the run's (to make a long
    /// session compact).
    #[serde(default)]
    pub context_window: Option<u64>,
    /// More steps after `prompt`: messages and rewinds.
    #[serde(default)]
    pub turns: Vec<TurnFile>,
    /// Laid over the agent's `config.toml` for this task (`[config.mcp] enabled = true`, ...);
    /// string values may hold placeholders (see [`Placeholders`]).
    #[serde(default)]
    pub config: Option<toml::Table>,
    /// A task that takes hours (a very long session): `manthan-eval run` skips it unless
    /// `--slow` is given. `check-tasks` always checks it.
    #[serde(default)]
    pub slow: bool,
}

impl TaskFile {
    /// The session's steps: the first prompt, then `turns` in order.
    pub fn steps(&self) -> Vec<Step> {
        let mut out = vec![Step::Prompt(self.prompt.clone())];
        for turn in &self.turns {
            if let Some(p) = &turn.prompt {
                out.push(Step::Prompt(p.clone()));
            } else if let Some(r) = turn.rewind {
                out.push(Step::Rewind {
                    turn: r.turn,
                    scope: r.scope,
                    before: r.before,
                });
            }
        }
        out
    }

    /// Problems `load_task` refuses.
    fn problems(&self) -> Option<String> {
        if self.prompt.trim().is_empty() {
            return Some("`prompt` is empty".to_owned());
        }
        if self.timeout_secs == Some(0)
            || self.max_steps == Some(0)
            || self.context_window == Some(0)
        {
            return Some(
                "`timeout_secs`, `max_steps` and `context_window` must be positive".to_owned(),
            );
        }
        let mut prompts = 1;
        for (n, turn) in self.turns.iter().enumerate() {
            let n = n + 1;
            match (&turn.prompt, &turn.rewind) {
                (Some(p), None) if p.trim().is_empty() => {
                    return Some(format!("turns[{n}]: `prompt` is empty"));
                }
                (Some(_), None) => prompts += 1,
                (None, Some(r)) if r.turn == 0 || r.turn > prompts => {
                    return Some(format!(
                        "turns[{n}]: `rewind.turn` must name an earlier message turn (1 to {prompts})"
                    ));
                }
                (None, Some(_)) => {}
                _ => {
                    return Some(format!(
                        "turns[{n}]: set exactly one of `prompt` and `rewind`"
                    ));
                }
            }
        }
        None
    }
}

/// A loaded task.
#[derive(Debug, Clone, PartialEq)]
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

    /// Files for the throwaway Manthan home, if the task has any.
    pub fn home(&self) -> Option<PathBuf> {
        let dir = self.dir.join("home");
        dir.is_dir().then_some(dir)
    }

    /// The suite directory the task is in.
    pub fn suite_dir(&self) -> PathBuf {
        self.dir.parent().map(Path::to_path_buf).unwrap_or_default()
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
    /// `run.json`: what the agent did (tools used, compactions, ...), as the checker sees it in
    /// `EVAL_RUN`; an empty record when absent.
    pub run: Option<PathBuf>,
}

impl Solution {
    fn at(dir: &Path, label: &str) -> Self {
        let some = |p: PathBuf| p.exists().then_some(p);
        Self {
            label: label.to_owned(),
            files: some(dir.join("files")),
            answer: some(dir.join("answer.md")),
            delete: some(dir.join("delete.txt")),
            run: some(dir.join("run.json")),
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
    if let Some(problem) = spec.problems() {
        return Err(invalid(&problem));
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
    fn sessions_list_their_steps_in_order() {
        let spec = parse(
            "prompt = \"one\"\ncategory = \"rewind\"\nlanguage = \"py\"\n\
             [[turns]]\nprompt = \"two\"\n\
             [[turns]]\nrewind = { turn = 1, scope = \"files\" }\n\
             [[turns]]\nrewind = { turn = 2, before = true }\n\
             [[turns]]\nprompt = \"three\"\n\
             [config.checkpoints]\nenabled = true\n",
        )
        .unwrap();
        assert_eq!(spec.problems(), None);
        assert_eq!(
            spec.steps(),
            vec![
                Step::Prompt("one".into()),
                Step::Prompt("two".into()),
                Step::Rewind {
                    turn: 1,
                    scope: RewindScope::Files,
                    before: false
                },
                Step::Rewind {
                    turn: 2,
                    scope: RewindScope::Both,
                    before: true
                },
                Step::Prompt("three".into()),
            ]
        );
        assert!(spec.config.is_some());
    }

    #[test]
    fn bad_sessions_are_refused_with_the_reason() {
        let head = "prompt = \"one\"\ncategory = \"rewind\"\nlanguage = \"py\"\n";
        let cases = [
            ("[[turns]]\nrewind = { turn = 2 }\n", "earlier message turn"),
            ("[[turns]]\nrewind = { turn = 0 }\n", "earlier message turn"),
            ("[[turns]]\nprompt = \" \"\n", "`prompt` is empty"),
            ("[[turns]]\n", "exactly one"),
            (
                "[[turns]]\nprompt = \"x\"\nrewind = { turn = 1 }\n",
                "exactly one",
            ),
            ("context_window = 0\n", "must be positive"),
        ];
        for (tail, want) in cases {
            let spec = parse(&format!("{head}{tail}")).unwrap();
            let problem = spec.problems().unwrap_or_default();
            assert!(problem.contains(want), "{tail}: {problem}");
        }
        assert!(
            parse(&format!(
                "{head}[[turns]]\nrewind = {{ turn = 1, scope = \"all\" }}\n"
            ))
            .is_err()
        );
    }

    #[test]
    fn every_category_name_round_trips() {
        for c in Category::ALL {
            let text = format!(
                "prompt = \"x\"\ncategory = \"{}\"\nlanguage = \"x\"",
                c.as_str()
            );
            assert_eq!(parse(&text).unwrap().category, c);
        }
    }
}
