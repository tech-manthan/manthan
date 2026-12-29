//! The configurable parts of the status line: the git branch (`ui.status_git_branch`), what
//! is left of the plan's quota (`ui.status_quota`), and a status line command (`statusLine` in
//! the settings, or `ui.status_line_command`) whose first output line replaces the built-in
//! line. The command gets the session state as JSON on standard input and runs off the input
//! loop with a time limit.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::server::Account;

/// How long a status line command may run.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);

/// Most characters kept of the command's line.
const MAX_CHARS: usize = 400;

/// What the status line command reads on standard input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusInput {
    /// Session id, once there is one.
    pub session_id: Option<String>,
    /// `<provider>/<model>`.
    pub model: Option<String>,
    /// Permission mode.
    pub mode: String,
    /// Working directory.
    pub cwd: String,
    /// Project root.
    pub project_root: String,
    /// The git branch, when the project is a git checkout.
    pub git_branch: Option<String>,
    /// Context used, in tokens.
    pub context_used_tokens: Option<u64>,
    /// The model's window, in tokens.
    pub context_limit_tokens: Option<u64>,
    /// Tokens of the plan left today (server login with a daily limit).
    pub quota_left_tokens: Option<u64>,
    /// The output style chosen.
    pub output_style: Option<String>,
    /// A turn is running.
    pub running: bool,
}

/// The status line command and whether it may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusCommand {
    /// Shell command.
    pub command: String,
    /// Run it at most this often.
    pub refresh: Duration,
}

/// The command to use: the settings' `statusLine` (only from a trusted layer: a project's
/// files may not run commands before the folder is trusted), else `ui.status_line_command`.
/// The second value is a warning when a project's `statusLine` was skipped.
pub fn choose(
    settings: Option<&manthan_settings::Sourced<manthan_settings::StatusLineSettings>>,
    trusted: bool,
    ui_command: &str,
    ui_refresh_ms: u64,
) -> (Option<StatusCommand>, Option<String>) {
    let mut warning = None;
    if let Some(s) = settings {
        // The merge already drops it from an untrusted project; this guards the same rule.
        if s.source.is_project() && !trusted {
            warning = Some(
                "statusLine in this project's settings is skipped until the folder is trusted"
                    .to_owned(),
            );
        } else if !s.value.command.trim().is_empty() {
            return (
                Some(StatusCommand {
                    command: s.value.command.clone(),
                    refresh: Duration::from_millis(
                        s.value.refresh_ms.unwrap_or(ui_refresh_ms).max(100),
                    ),
                }),
                None,
            );
        }
    }
    let command = ui_command.trim();
    let chosen = (!command.is_empty()).then(|| StatusCommand {
        command: command.to_owned(),
        refresh: Duration::from_millis(ui_refresh_ms.max(100)),
    });
    (chosen, warning)
}

/// Runs `command` with `input` as JSON on stdin in `cwd`; its first non-empty output line,
/// without control characters, or why it failed.
pub async fn run(command: &str, input: &StatusInput, cwd: &Path) -> Result<String, String> {
    use tokio::io::AsyncWriteExt as _;
    let command = expand_home(command);
    let mut child = shell(&command)
        .current_dir(cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start the status line command: {e}"))?;
    let json = serde_json::to_vec(input).map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        // A command that does not read its input is fine.
        let _ = stdin.write_all(&json).await;
    }
    let output = tokio::time::timeout(COMMAND_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| {
            format!(
                "the status line command took longer than {}s",
                COMMAND_TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "the status line command exited with {}",
            output.status
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(clean(
        text.lines().find(|l| !l.trim().is_empty()).unwrap_or(""),
    ))
}

#[cfg(unix)]
fn shell(command: &str) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("sh");
    c.arg("-c").arg(command);
    c
}

#[cfg(windows)]
fn shell(command: &str) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("cmd");
    c.arg("/C").arg(command);
    c
}

/// `~/x` with the home directory.
fn expand_home(command: &str) -> String {
    match (command.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => format!("{}/{rest}", home.display()),
        _ => command.to_owned(),
    }
}

/// `line` without escape sequences and control characters (they would break the screen), at
/// most [`MAX_CHARS`] characters.
pub fn clean(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI `ESC [ ... final` and OSC `ESC ] ... BEL/ST` are dropped whole.
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\u{7}' || (n == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if c.is_control() {
            continue;
        }
        out.push(c);
        if out.chars().count() >= MAX_CHARS {
            break;
        }
    }
    out.trim().to_owned()
}

/// The branch checked out in the git repository at `root` (`None`: not a checkout, or a
/// detached head, shown as the short commit). Reads `.git/HEAD` (or the `gitdir:` a worktree's
/// `.git` file names); runs no program.
pub fn git_branch(root: &Path) -> Option<String> {
    let dot_git = root.join(".git");
    let git_dir: PathBuf = if dot_git.is_file() {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let dir = text.trim().strip_prefix("gitdir:")?.trim();
        let dir = PathBuf::from(dir);
        if dir.is_absolute() {
            dir
        } else {
            root.join(dir)
        }
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: ") {
        Some(r) => Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_owned()),
        None if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) => {
            Some(head[..7].to_owned())
        }
        None => None,
    }
}

/// Tokens left of the plan's daily limit (`None`: no limit, or no plan).
pub fn quota_left(account: &Account) -> Option<u64> {
    let plan = account.plan.as_ref()?;
    if plan.tokens_per_day == 0 {
        return None;
    }
    let used = account.usage_today.unwrap_or_default().total_tokens;
    Some(plan.tokens_per_day.saturating_sub(used))
}

/// What the status line shows about the quota.
pub fn quota_text(account: &Result<Account, String>) -> String {
    match account {
        Ok(a) => match (quota_left(a), &a.plan) {
            (Some(left), Some(plan)) => format!(
                "quota {} left of {}",
                super::format::tokens(left),
                super::format::tokens(plan.tokens_per_day)
            ),
            _ => "no daily limit".to_owned(),
        },
        Err(_) => "quota unknown".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use manthan_settings::{SettingsSource, Sourced, StatusLineSettings};

    use super::*;
    use crate::server::{PlanInfo, TokenTotals};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "manthan-statusline-{name}-{}-{}",
            std::process::id(),
            crate::files::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn branch_from_head_worktree_and_detached() {
        let repo = temp("repo");
        assert_eq!(git_branch(&repo), None);
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        assert_eq!(git_branch(&repo).as_deref(), Some("feature/x"));
        std::fs::write(repo.join(".git/HEAD"), "0123456789abcdef0123\n").unwrap();
        assert_eq!(git_branch(&repo).as_deref(), Some("0123456"));
        std::fs::write(repo.join(".git/HEAD"), "garbage\n").unwrap();
        assert_eq!(git_branch(&repo), None);
        // A worktree: `.git` is a file naming the real git dir.
        let wt = temp("worktree");
        let gitdir = repo.join(".git/worktrees/wt");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/ws\n").unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        assert_eq!(git_branch(&wt).as_deref(), Some("ws"));
        std::fs::write(wt.join(".git"), "not a gitdir line").unwrap();
        assert_eq!(git_branch(&wt), None);
        let _ = std::fs::remove_dir_all(repo);
        let _ = std::fs::remove_dir_all(wt);
    }

    #[test]
    fn escapes_and_controls_are_removed() {
        assert_eq!(clean("\u{1b}[31mred\u{1b}[0m text\u{7}"), "red text");
        assert_eq!(clean("a\u{1b}]0;title\u{7}b"), "ab");
        assert_eq!(clean("a\u{1b}]8;;x\u{1b}\\b"), "ab");
        assert_eq!(clean(&"x".repeat(1000)).len(), MAX_CHARS);
        assert_eq!(clean("  tab\there  "), "tabhere");
    }

    #[test]
    fn quota() {
        let mut a = Account {
            plan: Some(PlanInfo {
                tokens_per_day: 1000,
                ..PlanInfo::default()
            }),
            usage_today: Some(TokenTotals {
                total_tokens: 300,
                ..TokenTotals::default()
            }),
            ..Account::default()
        };
        assert_eq!(quota_left(&a), Some(700));
        assert_eq!(quota_text(&Ok(a.clone())), "quota 700 left of 1.0k");
        a.plan.as_mut().unwrap().tokens_per_day = 0;
        assert_eq!(quota_left(&a), None);
        assert_eq!(quota_text(&Ok(a)), "no daily limit");
        assert_eq!(quota_text(&Err("x".into())), "quota unknown");
    }

    #[test]
    fn the_settings_command_needs_a_trusted_layer() {
        let project = Sourced {
            value: StatusLineSettings {
                command: "echo project".into(),
                refresh_ms: Some(50),
            },
            source: SettingsSource::Project,
        };
        let (c, w) = choose(Some(&project), false, "echo ui", 2000);
        assert_eq!(c.unwrap().command, "echo ui");
        assert!(w.unwrap().contains("skipped"));
        let (c, w) = choose(Some(&project), true, "echo ui", 2000);
        let c = c.unwrap();
        assert_eq!(c.command, "echo project");
        assert_eq!(c.refresh, Duration::from_millis(100), "at least 100 ms");
        assert!(w.is_none());
        assert_eq!(choose(None, true, "  ", 1000), (None, None));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_command_reads_the_state_and_gives_its_first_line() {
        let dir = temp("cmd");
        let input = StatusInput {
            session_id: None,
            model: Some("local/tiny".into()),
            mode: "default".into(),
            cwd: dir.display().to_string(),
            project_root: dir.display().to_string(),
            git_branch: Some("main".into()),
            context_used_tokens: Some(10),
            context_limit_tokens: Some(100),
            quota_left_tokens: None,
            output_style: None,
            running: false,
        };
        let line = run(
            r#"printf '\n'; sed 's/.*"model":"\([^"]*\)".*/model is \1/'; echo; echo second"#,
            &input,
            &dir,
        )
        .await
        .unwrap();
        assert_eq!(line, "model is local/tiny");
        let err = run("exit 3", &input, &dir).await.unwrap_err();
        assert!(err.contains("exited"), "{err}");
        let err = run("sleep 10", &input, &dir).await.unwrap_err();
        assert!(err.contains("longer than"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
