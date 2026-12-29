//! What the informational slash commands show (`/status`, `/cost`, `/doctor`, `/config`,
//! `/terminal-setup`, `/bug`, `/version`, `/release-notes`) and the work behind `/export`,
//! `/copy`, `/diff`, `/review` and `/memory`. Formatting is kept apart from the loop so it can
//! be tested on its own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use manthan_agent_protocol::{ModelRef, PermissionMode, ThreadId, Usage};
use manthan_providers::{ModelProvider, TokenSource as _};
use url::Url;

use super::app::Block;
use super::format::tokens;
use crate::config::{Source, model_label};
use crate::credentials::{self, StoredLogin};
use crate::server::{Account, ServerClient};

/// The CLI's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `/version`.
pub fn version_line() -> String {
    format!(
        "manthan {VERSION} ({} {})",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// `/release-notes`: there is no changelog yet, so the version and where the documentation
/// is (on the configured server; no address is built in).
pub fn release_notes_lines(server: Option<&Url>) -> Vec<String> {
    let mut lines = vec![version_line(), String::new()];
    lines.push("There are no release notes yet: this is an early build.".into());
    match server {
        Some(url) => lines.push(format!(
            "What the CLI does: {}/docs/cli/",
            url.as_str().trim_end_matches('/')
        )),
        None => lines.push(
            "The documentation is at /docs/cli/ on your Manthan Server (log in with /login)."
                .into(),
        ),
    }
    lines
}

/// What `/status` adds to the lines of `manthan status`.
#[derive(Debug, Clone)]
pub struct SessionState {
    /// This session.
    pub session: Option<ThreadId>,
    /// The model in use.
    pub model: Option<ModelRef>,
    /// The permission mode.
    pub mode: PermissionMode,
    /// The working directory.
    pub cwd: PathBuf,
    /// Settings files and overrides in effect, one line each.
    pub sources: Vec<String>,
}

/// `/status`: the lines of `manthan status` (local files only), then the session's state.
pub fn status_lines(base: Vec<String>, state: &SessionState) -> Vec<String> {
    let mut lines = base;
    lines.push(format!(
        "session:  {}",
        state
            .session
            .map_or_else(|| "not started".to_owned(), |id| id.to_string())
    ));
    lines.push(format!(
        "in use:   {}",
        state
            .model
            .as_ref()
            .map_or_else(|| "no model".to_owned(), model_label)
    ));
    lines.push(format!("mode:     {}", super::app::mode_name(state.mode)));
    lines.push(format!("cwd:      {}", state.cwd.display()));
    if !state.sources.is_empty() {
        lines.push("sources:".into());
        lines.extend(state.sources.iter().map(|s| format!("  {s}")));
    }
    lines
}

/// The settings files and overrides that apply, for `/status`.
pub fn settings_sources(
    home: &Path,
    project_root: &Path,
    config_path: &Path,
    env: &[(String, String)],
    sets: &[(String, String)],
) -> Vec<String> {
    use manthan_permissions::{SettingsLayer, settings_path};
    let mut lines = vec![format!(
        "config file {}{}",
        config_path.display(),
        if config_path.exists() {
            ""
        } else {
            " (not created)"
        }
    )];
    for (layer, name) in [
        (SettingsLayer::User, "user settings"),
        (SettingsLayer::Project, "project settings"),
        (SettingsLayer::Local, "local settings"),
    ] {
        let path = settings_path(layer, home, project_root);
        if path.exists() {
            lines.push(format!("{name} {}", path.display()));
        }
    }
    let names: Vec<&str> = env
        .iter()
        .map(|(k, _)| k.as_str())
        .filter(|k| !crate::config::RESERVED_ENV.iter().any(|r| k.ends_with(r)))
        .collect();
    if !names.is_empty() {
        lines.push(format!("environment {}", names.join(", ")));
    }
    if !sets.is_empty() {
        lines.push(format!("--set ({} keys)", sets.len()));
    }
    lines
}

/// The account behind the stored login of `server`, or why it could not be read. `None`
/// when there is no server or no login.
pub async fn fetch_account(home: &Path, server: Option<&Url>) -> Option<Result<Account, String>> {
    let server = server?;
    let login = match StoredLogin::load(home, server) {
        Ok(Some(login)) => login,
        Ok(None) => return None,
        Err(e) => return Some(Err(e.to_string())),
    };
    let token = match login.token().await {
        Ok(t) => t,
        Err(e) => return Some(Err(e.to_string())),
    };
    let client = match ServerClient::new(server.clone()) {
        Ok(c) => c,
        Err(e) => return Some(Err(e.to_string())),
    };
    Some(
        client
            .account(token.expose())
            .await
            .map_err(|e| e.to_string()),
    )
}

/// `/cost`: this session's tokens and, from the server, the plan's limits and today's use.
pub fn usage_lines(session: Usage, account: Option<&Result<Account, String>>) -> Vec<String> {
    let mut lines = vec![format!(
        "this session: {} in, {} out{}",
        tokens(session.input_tokens),
        tokens(session.output_tokens),
        if session.cache_read_tokens > 0 {
            format!(
                ", {} from the prompt cache",
                tokens(session.cache_read_tokens)
            )
        } else {
            String::new()
        }
    )];
    match account {
        None => lines.push(
            "no server login: limits and daily use are shown when you are logged in (/login)"
                .into(),
        ),
        Some(Err(e)) => lines.push(format!("could not read your account: {e}")),
        Some(Ok(account)) => {
            let used = account.usage_today.unwrap_or_default();
            match &account.plan {
                Some(plan) => {
                    let name = if plan.display_name.is_empty() {
                        &plan.name
                    } else {
                        &plan.display_name
                    };
                    lines.push(format!("plan: {name}"));
                    if plan.tokens_per_day > 0 {
                        let left = plan.tokens_per_day.saturating_sub(used.total_tokens);
                        lines.push(format!(
                            "today (UTC): {} of {} tokens used, {} left",
                            tokens(used.total_tokens),
                            tokens(plan.tokens_per_day),
                            tokens(left)
                        ));
                    } else {
                        lines.push(format!(
                            "today (UTC): {} tokens used, no daily limit",
                            tokens(used.total_tokens)
                        ));
                    }
                    lines.push(format!(
                        "limits: {} requests a minute, {} at once, context {}, answers up to {} tokens",
                        plan.rpm,
                        plan.concurrent_streams,
                        tokens(plan.max_context),
                        tokens(plan.max_output_tokens)
                    ));
                }
                None => lines.push(format!(
                    "today (UTC): {} tokens used",
                    tokens(used.total_tokens)
                )),
            }
            lines.push(format!(
                "  ({} prompt, {} completion)",
                tokens(used.prompt_tokens),
                tokens(used.completion_tokens)
            ));
        }
    }
    lines
}

/// One `/doctor` check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// What was checked.
    pub name: &'static str,
    /// It passed.
    pub ok: bool,
    /// What was found.
    pub detail: String,
    /// What to do when it failed.
    pub fix: Option<String>,
}

impl Check {
    fn pass(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            ok: true,
            detail: detail.into(),
            fix: None,
        }
    }

    fn fail(name: &'static str, detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            name,
            ok: false,
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }
}

/// The lines of `/doctor`: `ok` or `FAIL`, the check, what was found, and the fix.
pub fn check_lines(checks: &[Check]) -> Vec<String> {
    let mut lines = Vec::new();
    for c in checks {
        lines.push(format!(
            "{}  {:<16} {}",
            if c.ok { "ok  " } else { "FAIL" },
            c.name,
            c.detail
        ));
        if let Some(fix) = &c.fix {
            lines.push(format!("      {:<16} fix: {fix}", ""));
        }
    }
    let failed = checks.iter().filter(|c| !c.ok).count();
    lines.push(String::new());
    lines.push(if failed == 0 {
        "Everything looks right.".into()
    } else {
        format!("{failed} of {} checks failed.", checks.len())
    });
    lines
}

/// What `/doctor` checks.
pub struct DoctorInput {
    /// The Manthan home.
    pub home: PathBuf,
    /// The config file and the environment it was loaded with.
    pub config_path: PathBuf,
    /// `MANTHAN_CLI_*` variables and `--set` values.
    pub env: Vec<(String, String)>,
    /// `[server] url`.
    pub server: Option<Url>,
    /// The model in use.
    pub model: Option<ModelRef>,
    /// Why the model's provider cannot be used, if it cannot.
    pub provider_problem: Option<String>,
    /// The providers.
    pub providers: BTreeMap<String, Arc<dyn ModelProvider>>,
}

/// Runs the `/doctor` checks: the config file, the server, the login, the model, git.
#[allow(clippy::too_many_lines)] // one block per check
pub async fn doctor(input: DoctorInput) -> Vec<Check> {
    let mut checks = Vec::new();
    checks.push(
        match crate::config::load(&input.config_path, input.env.clone()) {
            Ok(_) if input.config_path.exists() => {
                Check::pass("config file", input.config_path.display().to_string())
            }
            Ok(_) => Check::pass("config file", "none yet (built-in defaults)"),
            Err(e) => Check::fail(
                "config file",
                e.to_string(),
                "correct the file (`manthan config path` prints where it is)",
            ),
        },
    );
    match &input.server {
        None => checks.push(Check::fail(
            "server",
            "no server configured",
            "run /login <server-url> (the server's public_url)",
        )),
        Some(url) => {
            let key = credentials::server_key(url);
            let reach = match ServerClient::new(url.clone()) {
                Ok(client) => client.ready().await,
                Err(e) => Err(e),
            };
            checks.push(match reach {
                Ok(200) => Check::pass("server", format!("{key} is ready")),
                Ok(status) => Check::fail(
                    "server",
                    format!("{key} answers but is not ready (HTTP {status})"),
                    "the server's admin can see why on the admin page; try again shortly",
                ),
                Err(e) => Check::fail(
                    "server",
                    e.to_string(),
                    "check the URL in config.toml and your network (VPN, tunnel)",
                ),
            });
            checks.push(match fetch_account(&input.home, Some(url)).await {
                None => Check::fail("login", "not logged in", "run /login"),
                Some(Ok(account)) => Check::pass(
                    "login",
                    if account.email.is_empty() {
                        "valid".to_owned()
                    } else {
                        format!("valid ({})", account.email)
                    },
                ),
                Some(Err(e)) => Check::fail("login", e, "run /login again"),
            });
        }
    }
    checks.push(match &input.model {
        None => Check::fail(
            "model",
            "no model selected",
            "pick one with /model, or run /login",
        ),
        Some(m) => match (&input.provider_problem, input.providers.get(&m.provider)) {
            (Some(problem), _) => {
                Check::fail("model", problem.clone(), "fix the provider in config.toml")
            }
            (None, None) => Check::fail(
                "model",
                format!("no provider named {}", m.provider),
                "add it with `manthan config init`, or pick another model with /model",
            ),
            (None, Some(provider)) => match provider.list_models().await {
                Ok(list) if list.iter().any(|x| x.id == m.model) => {
                    Check::pass("model", format!("{} is offered", model_label(m)))
                }
                Ok(list) => Check::fail(
                    "model",
                    format!(
                        "{} is not offered by {} ({} models listed)",
                        model_label(m),
                        m.provider,
                        list.len()
                    ),
                    "pick one with /model",
                ),
                Err(e) => Check::fail(
                    "model",
                    format!("could not list {}'s models: {e}", m.provider),
                    "check the login and the provider's URL",
                ),
            },
        },
    });
    if let Ok(config) = crate::config::load(&input.config_path, input.env.clone()) {
        let sandbox = manthan_sandbox::detect(&config.sandbox);
        let line = manthan_sandbox::status::doctor_line(&config.sandbox, &sandbox.status());
        checks.push(Check {
            name: "sandbox",
            ok: line.ok,
            detail: line.detail,
            fix: line.fix,
        });
    }
    checks.push(
        match std::process::Command::new("git").arg("--version").output() {
            Ok(out) if out.status.success() => Check::pass(
                "git",
                String::from_utf8_lossy(&out.stdout).trim().to_owned(),
            ),
            Ok(_) | Err(_) => Check::fail(
                "git",
                "not found",
                "install git (/diff and /review need it)",
            ),
        },
    );
    checks
}

/// `/config [prefix]`: the effective settings with where each came from.
pub fn config_lines(rows: &[(String, String, Source)], filter: Option<&str>) -> Vec<String> {
    let shown: Vec<&(String, String, Source)> = rows
        .iter()
        .filter(|(k, _, _)| filter.is_none_or(|f| k.starts_with(f)))
        .collect();
    let width = shown
        .iter()
        .map(|(k, _, _)| k.len())
        .max()
        .unwrap_or(0)
        .min(40);
    let mut lines: Vec<String> = shown
        .iter()
        .map(|(k, v, s)| format!("{k:<width$}  {v}  ({})", s.label()))
        .collect();
    if lines.is_empty() {
        lines.push(format!(
            "no setting starts with {}",
            filter.unwrap_or_default()
        ));
    }
    lines.push(String::new());
    lines.push(
        "Later wins: default, config file, environment (MANTHAN_CLI_*), --set; the server's \
         policy can only tighten. Change a [ui] key with /config set ui.<key> <value>."
            .into(),
    );
    lines
}

/// The conversation as Markdown, for `/export` and `/copy all`.
#[allow(clippy::format_push_string)] // a few small pieces
pub fn export_markdown(
    blocks: &[Block],
    session: Option<ThreadId>,
    model: Option<&ModelRef>,
) -> String {
    let mut out = String::from("# Manthan session");
    if let Some(id) = session {
        out.push_str(&format!(" {id}"));
    }
    out.push_str("\n\n");
    if let Some(m) = model {
        out.push_str(&format!("Model: `{}`\n\n", model_label(m)));
    }
    for block in blocks {
        match block {
            Block::User(text) => out.push_str(&format!("## You\n\n{}\n\n", text.trim_end())),
            Block::Assistant { text, .. } if !text.trim().is_empty() => {
                out.push_str(&format!("## Assistant\n\n{}\n\n", text.trim_end()));
            }
            Block::Tool(tool) => {
                out.push_str(&format!("**{}**: `{}`\n\n", tool.tool, tool.summary));
                if let Some(diff) = &tool.diff {
                    out.push_str(&format!("```diff\n{}\n```\n\n", diff.trim_end()));
                } else if !tool.output.trim().is_empty() {
                    let output: String = tool.output.trim_end().chars().take(4000).collect();
                    out.push_str(&format!("```text\n{output}\n```\n\n"));
                }
            }
            Block::Warning(text) => out.push_str(&format!("> Warning: {text}\n\n")),
            Block::Error(text) => out.push_str(&format!("> Error: {text}\n\n")),
            _ => {}
        }
    }
    out
}

/// The default `/export` file name.
pub fn export_name(session: Option<ThreadId>) -> String {
    match session {
        Some(id) => format!("manthan-session-{id}.md"),
        None => "manthan-session.md".into(),
    }
}

/// Writes `text` to `name` (relative to `dir`), never over an existing file.
pub fn export_to(dir: &Path, name: &str, text: &str) -> Result<PathBuf, String> {
    use std::io::Write as _;
    let path = dir.join(name);
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "{} exists; give another name: /export <file>",
                path.display()
            ));
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    file.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// The text of the last assistant answer.
pub fn last_answer(blocks: &[Block]) -> Option<&str> {
    blocks.iter().rev().find_map(|b| match b {
        Block::Assistant { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
        _ => None,
    })
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| format!("git: {e} (is git installed?)"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// `/diff`: the uncommitted changes (staged and not) and the untracked files.
pub fn git_diff(root: &Path) -> Result<(String, Vec<String>), String> {
    git(root, &["rev-parse", "--git-dir"])
        .map_err(|_| "this project is not a git repository".to_owned())?;
    let diff = if let Ok(d) = git(root, &["diff", "--no-color", "--no-ext-diff", "HEAD"]) {
        d
    } else {
        // No commit yet: the staged and the unstaged changes.
        let staged = git(root, &["diff", "--no-color", "--no-ext-diff", "--cached"])?;
        let unstaged = git(root, &["diff", "--no-color", "--no-ext-diff"])?;
        format!("{staged}{unstaged}")
    };
    let untracked = git(root, &["ls-files", "--others", "--exclude-standard"])?
        .lines()
        .map(str::to_owned)
        .collect();
    Ok((diff, untracked))
}

/// The task `/review` sends: the uncommitted changes, or `target` (a branch, commit or
/// range such as `main..HEAD`).
pub fn review_prompt(target: Option<&str>) -> Result<String, String> {
    let what = match target.map(str::trim).filter(|t| !t.is_empty()) {
        None => {
            "the uncommitted changes in this repository (run `git status` and `git diff HEAD`; \
                 also look at untracked files)"
                .to_owned()
        }
        Some(t) => {
            let allowed = |c: char| c.is_ascii_alphanumeric() || "._/-~^@{}:".contains(c);
            if !t.chars().all(allowed) || t.starts_with('-') {
                return Err(format!(
                    "{t} is not a branch, commit or range (e.g. main..HEAD)"
                ));
            }
            format!("the changes in `{t}` (run `git log --oneline {t}` and `git diff {t}`)")
        }
    };
    Ok(format!(
        "Review {what}. Read the changed files where you need more context. Look for bugs, \
         missed edge cases, security problems, error handling, unclear code and missing tests. \
         Do not edit any files. Report the findings ordered by severity, each with the file and \
         line, what is wrong and a concrete fix, and end with a one-line verdict. If there is \
         nothing to review, say so."
    ))
}

/// The project instructions file the agent loads (`AGENTS.md` at the project root), created
/// when missing.
pub fn memory_file(root: &Path) -> Result<PathBuf, String> {
    let path = root.join("AGENTS.md");
    if !path.exists() {
        std::fs::write(
            &path,
            "# Project instructions\n\nInstructions for coding agents working in this project.\n",
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(path)
}

/// The editor from `$VISUAL`, else `$EDITOR`, split into the program and its arguments.
pub fn editor_command(visual: Option<String>, editor: Option<String>) -> Option<Vec<String>> {
    [visual, editor]
        .into_iter()
        .flatten()
        .map(|e| e.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .find(|parts| !parts.is_empty())
}

/// What `/terminal-setup` explains for the terminal it runs in. `term_program` is
/// `$TERM_PROGRAM`, `term` is `$TERM`, `windows_terminal` whether `$WT_SESSION` is set, and
/// `enhanced` whether the terminal already reports Shift+Enter.
pub fn terminal_setup_lines(
    term_program: Option<&str>,
    term: Option<&str>,
    windows_terminal: bool,
    enhanced: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    if enhanced {
        lines.push("This terminal reports Shift+Enter already: it adds a new line.".into());
        lines.push(String::new());
    }
    let kind = if windows_terminal {
        "windows-terminal"
    } else {
        match term_program.unwrap_or_default() {
            "iTerm.app" => "iterm",
            "vscode" => "vscode",
            "Apple_Terminal" => "apple",
            "WezTerm" | "ghostty" => "native",
            _ if term.is_some_and(|t| t.contains("kitty") || t.contains("foot")) => "native",
            _ => "unknown",
        }
    };
    match kind {
        "iterm" => lines.extend([
            "iTerm2: Settings > Profiles > Keys > Key Mappings, press +, then".into(),
            "  Keyboard Shortcut: Shift+Return".into(),
            "  Action: Send Hex Code, value 0x1b 0x0d".into(),
            "(that sends Alt+Enter, which manthan reads as a new line).".into(),
        ]),
        "vscode" => lines.extend([
            "VS Code terminal: run \"Preferences: Open Keyboard Shortcuts (JSON)\" and add:".into(),
            "  { \"key\": \"shift+enter\", \"command\": \"workbench.action.terminal.sendSequence\",".into(),
            "    \"args\": { \"text\": \"\\u001b\\r\" }, \"when\": \"terminalFocus\" }".into(),
        ]),
        "apple" => lines.extend([
            "Apple Terminal cannot send Shift+Enter apart from Enter. Instead:".into(),
            "  Settings > Profiles > Keyboard: turn on \"Use Option as Meta key\",".into(),
            "  then Option+Enter adds a new line.".into(),
        ]),
        "windows-terminal" => lines.extend([
            "Windows Terminal: Settings > Open JSON file, and add to \"actions\":".into(),
            "  { \"command\": { \"action\": \"sendInput\", \"input\": \"\\u001b\\r\" }, \"keys\": \"shift+enter\" }".into(),
        ]),
        "native" => lines.push(
            "This terminal supports the kitty keyboard protocol: Shift+Enter works as it is."
                .into(),
        ),
        _ => lines.push(format!(
            "Unknown terminal ({}). If Shift+Enter sends the message, map it to send Esc then \
             Return (\\u001b\\r), which is Alt+Enter.",
            term_program.or(term).unwrap_or("TERM_PROGRAM not set")
        )),
    }
    lines.push(String::new());
    lines.push(
        "In every terminal: Alt+Enter or Ctrl+J add a new line, and so does \\ before Enter. \
         manthan never edits your terminal's settings itself."
            .into(),
    );
    lines
}

/// `/bug`: how to report a problem, with what to include (nothing is sent anywhere).
pub fn bug_lines(session: Option<ThreadId>, model: Option<&ModelRef>, log: &Path) -> Vec<String> {
    vec![
        "To report a problem, open an issue in the Manthan repository or tell your server's \
         admin, and include:"
            .into(),
        format!("  version: {}", version_line()),
        format!(
            "  session: {}",
            session.map_or_else(|| "not started".to_owned(), |id| id.to_string())
        ),
        format!(
            "  model:   {}",
            model.map_or_else(|| "none".to_owned(), model_label)
        ),
        "  what you did, what you expected, and what happened instead.".into(),
        String::new(),
        format!(
            "For a log, start manthan with RUST_LOG=debug; it is written to {}. Look it over \
             before you share it.",
            log.display()
        ),
        "/export writes this conversation to a Markdown file you can attach.".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{PlanInfo, TokenTotals};

    #[test]
    fn usage_shows_the_session_and_what_is_left() {
        let session = Usage {
            input_tokens: 1200,
            output_tokens: 300,
            ..Usage::default()
        };
        let lines = usage_lines(session, None);
        assert!(
            lines[0].contains("1.2k in") || lines[0].contains("1200"),
            "{lines:?}"
        );
        assert!(lines[1].contains("/login"));
        let account = Ok(Account {
            email: "a@example.org".into(),
            plan: Some(PlanInfo {
                display_name: "Member".into(),
                tokens_per_day: 10_000,
                rpm: 30,
                ..PlanInfo::default()
            }),
            usage_today: Some(TokenTotals {
                prompt_tokens: 1000,
                completion_tokens: 1500,
                total_tokens: 2500,
            }),
        });
        let text = usage_lines(session, Some(&account)).join("\n");
        assert!(text.contains("plan: Member"), "{text}");
        assert!(text.contains("left"), "{text}");
        assert!(text.contains("30 requests a minute"), "{text}");
        let text = usage_lines(session, Some(&Err("HTTP 401".into()))).join("\n");
        assert!(text.contains("HTTP 401"));
    }

    #[test]
    fn check_lines_say_ok_fail_and_the_fix() {
        let lines = check_lines(&[
            Check::pass("git", "git version 2"),
            Check::fail("login", "not logged in", "run /login"),
        ]);
        assert!(lines[0].starts_with("ok"));
        assert!(lines[1].starts_with("FAIL"));
        assert!(lines[2].contains("fix: run /login"));
        assert_eq!(lines.last().unwrap(), "1 of 2 checks failed.");
    }

    #[test]
    fn review_prompts_and_bad_targets() {
        assert!(review_prompt(None).unwrap().contains("uncommitted"));
        assert!(
            review_prompt(Some("main..HEAD"))
                .unwrap()
                .contains("`main..HEAD`")
        );
        assert!(review_prompt(Some("a; rm -rf /")).is_err());
        assert!(review_prompt(Some("--output=x")).is_err());
    }

    #[test]
    fn export_and_last_answer() {
        let blocks = vec![
            Block::User("hi".into()),
            Block::Assistant {
                id: manthan_agent_protocol::ItemId::new_v7(),
                text: "first".into(),
            },
            Block::Notice("x".into()),
            Block::Assistant {
                id: manthan_agent_protocol::ItemId::new_v7(),
                text: "second".into(),
            },
        ];
        assert_eq!(last_answer(&blocks), Some("second"));
        let md = export_markdown(&blocks, None, None);
        assert!(md.contains("## You\n\nhi"));
        assert!(md.contains("## Assistant\n\nsecond"));
        let dir = std::env::temp_dir().join(format!("manthan-export-{}", crate::files::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = export_to(&dir, "out.md", &md).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), md);
        let again = export_to(&dir, "out.md", "other").unwrap_err();
        assert!(again.contains("exists"), "{again}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            md,
            "not overwritten"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn terminal_setup_per_terminal() {
        let text = |p: Option<&str>, t: Option<&str>, wt: bool| {
            terminal_setup_lines(p, t, wt, false).join("\n")
        };
        assert!(text(Some("iTerm.app"), None, false).contains("0x1b 0x0d"));
        assert!(text(Some("vscode"), None, false).contains("sendSequence"));
        assert!(text(Some("Apple_Terminal"), None, false).contains("Option as Meta"));
        assert!(text(None, None, true).contains("sendInput"));
        assert!(text(None, Some("xterm-kitty"), false).contains("kitty keyboard protocol"));
        assert!(text(Some("other"), None, false).contains("Unknown terminal"));
        assert!(terminal_setup_lines(None, None, false, true)[0].contains("already"));
    }

    #[test]
    fn editor_and_release_notes() {
        assert_eq!(
            editor_command(None, Some("code -w".into())),
            Some(vec!["code".to_owned(), "-w".to_owned()])
        );
        assert_eq!(
            editor_command(Some("vim".into()), Some("nano".into())),
            Some(vec!["vim".to_owned()])
        );
        assert_eq!(editor_command(Some(" ".into()), None), None);
        let url = Url::parse("http://127.0.0.1:9/").unwrap();
        let lines = release_notes_lines(Some(&url)).join("\n");
        assert!(lines.contains("http://127.0.0.1:9/docs/cli/"), "{lines}");
        assert!(release_notes_lines(None).join("\n").contains("/login"));
    }
}
