//! The sandbox side of auto mode and of `sandbox.autoAllowBashIfSandboxed`
//! (`docs/specs/agent-settings.md` § Auto mode).
//!
//! The permission engine calls these after its deny and ask rules found nothing:
//! - [`auto_mode_available`]: whether auto mode may be chosen at all (the sandbox is switched on
//!   in `config.toml`, not off in settings, and works on this machine);
//! - [`bash_verdict`]: whether one `bash` command may run inside the sandbox without asking;
//! - [`always_ask_reason`]: the built-in list of outward-facing or destructive commands that
//!   ask even in auto mode;
//! - [`is_excluded`]: `sandbox.excludedCommands`, which run outside the sandbox (after the
//!   normal approval).
//!
//! The command line is split here with a small shell tokenizer (quotes, escapes, `;`, `&&`,
//! `||`, `|`, `&`, newlines, subshells, `$(…)` and backticks, `sh -c '…'` and `eval`). It errs
//! towards asking: anything it cannot split asks.

use std::path::Path;

use crate::{SandboxConfig, SandboxStatus};

/// Whether commands run sandboxed for this session, from the `config.toml` switch, the merged
/// `sandbox.enabled` setting (`None` when no layer sets it: on, when the config switch is on)
/// and the mechanism's status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunMode {
    /// Commands are confined.
    Sandboxed,
    /// The sandbox is not wanted; commands run as before.
    Off,
    /// Wanted but unavailable, and `fail_closed` is off: commands run unconfined after the
    /// normal approval; show this warning once.
    Unconfined {
        /// Why.
        warning: String,
    },
    /// Wanted but unavailable with `fail_closed`: every command asks first ("the sandbox is
    /// not available: …, run unconfined?").
    AskFirst {
        /// Why.
        reason: String,
    },
}

/// The run mode for a session.
#[must_use]
pub fn run_mode(config: &SandboxConfig, setting: Option<bool>, status: &SandboxStatus) -> RunMode {
    if !config.enabled || setting == Some(false) {
        return RunMode::Off;
    }
    match status {
        SandboxStatus::Available { .. } => RunMode::Sandboxed,
        SandboxStatus::Unavailable { reason } if config.fail_closed => RunMode::AskFirst {
            reason: reason.clone(),
        },
        SandboxStatus::Unavailable { reason } => RunMode::Unconfined {
            warning: format!("the sandbox is not available, commands run unconfined: {reason}"),
        },
        _ => RunMode::AskFirst {
            reason: "unknown sandbox state".to_owned(),
        },
    }
}

/// Whether auto mode may be chosen; the error says why not (for `ModeNotAllowed`).
pub fn auto_mode_available(
    config: &SandboxConfig,
    setting: Option<bool>,
    status: &SandboxStatus,
) -> Result<(), String> {
    match run_mode(config, setting, status) {
        RunMode::Sandboxed => Ok(()),
        RunMode::Off => Err(
            "auto mode needs the sandbox: set `[sandbox] enabled = true` in config.toml (and do \
             not turn `sandbox.enabled` off in settings)"
                .to_owned(),
        ),
        RunMode::Unconfined { warning } => Err(format!("auto mode needs the sandbox; {warning}")),
        RunMode::AskFirst { reason } => Err(format!(
            "auto mode needs the sandbox, which is not available: {reason}"
        )),
    }
}

/// What the engine knows about one `bash` call.
#[derive(Debug, Clone, Copy)]
pub struct BashCall<'a> {
    /// The command line.
    pub command: &'a str,
    /// The shell's directory.
    pub cwd: &'a Path,
    /// The project root.
    pub project_root: &'a Path,
}

/// The policy side: which mode asks for it and what the settings say.
#[derive(Debug, Clone, Copy)]
pub struct AutoAllow<'a> {
    /// The permission mode is `auto`.
    pub auto_mode: bool,
    /// `sandbox.autoAllowBashIfSandboxed` (for `default` and `accept-edits`).
    pub auto_allow_bash_if_sandboxed: bool,
    /// The session's [`RunMode`].
    pub run_mode: &'a RunMode,
    /// `sandbox.excludedCommands`.
    pub excluded: &'a [String],
}

/// The answer for one `bash` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BashVerdict {
    /// Neither auto mode nor the setting applies: the engine's normal mode default decides.
    NotApplicable,
    /// Run inside the sandbox without asking.
    RunSandboxed,
    /// Ask, for this reason.
    Ask(String),
}

/// Whether `call` may run sandboxed without asking.
#[must_use]
pub fn bash_verdict(call: &BashCall<'_>, allow: &AutoAllow<'_>) -> BashVerdict {
    if !allow.auto_mode && !allow.auto_allow_bash_if_sandboxed {
        return BashVerdict::NotApplicable;
    }
    match allow.run_mode {
        RunMode::Sandboxed => {}
        RunMode::Off => {
            return BashVerdict::Ask("commands run without the sandbox, so they ask".to_owned());
        }
        RunMode::Unconfined { warning } => return BashVerdict::Ask(warning.clone()),
        RunMode::AskFirst { reason } => {
            return BashVerdict::Ask(format!("the sandbox is not available: {reason}"));
        }
    }
    if is_excluded(call.command, allow.excluded) {
        return BashVerdict::Ask(
            "this command runs outside the sandbox (sandbox.excludedCommands)".to_owned(),
        );
    }
    if !crate::policy::is_within(call.cwd, call.project_root) {
        return BashVerdict::Ask("the command runs outside the project".to_owned());
    }
    match always_ask_reason(call.command) {
        Some(reason) => BashVerdict::Ask(reason),
        None => BashVerdict::RunSandboxed,
    }
}

/// Whether any simple command of `command` matches one of `patterns` (`docker:*` matches
/// commands that start with the word `docker`; `npm run build` matches exactly those words,
/// and `npm run:*` those words followed by anything).
#[must_use]
pub fn is_excluded(command: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let Ok(commands) = split_commands(command) else {
        return false;
    };
    commands.iter().any(|words| {
        let words = strip_wrappers(words);
        patterns.iter().any(|p| matches_pattern(words, p))
    })
}

fn matches_pattern(words: &[String], pattern: &str) -> bool {
    let (prefix, open) = match pattern.trim().strip_suffix(":*") {
        Some(p) => (p, true),
        None => (pattern.trim(), false),
    };
    let want: Vec<&str> = prefix.split_whitespace().collect();
    if want.is_empty() || words.len() < want.len() {
        return false;
    }
    let first_matches = |w: &String, p: &str| w == p || program_name(w) == p;
    let head_ok = first_matches(&words[0], want[0])
        && words[1..want.len()]
            .iter()
            .zip(&want[1..])
            .all(|(w, p)| w == p);
    head_ok && (open || words.len() == want.len())
}

/// Splits a command line into simple commands (each a list of words, quotes removed).
/// Commands inside `$(…)`, backticks, subshells and `sh -c '…'` / `eval` are included.
pub fn split_commands(line: &str) -> Result<Vec<Vec<String>>, String> {
    let mut out = Vec::new();
    split_into(line, &mut out, 0)?;
    Ok(out)
}

#[allow(clippy::too_many_lines)] // one arm per shell token kind
fn split_into(line: &str, out: &mut Vec<Vec<String>>, depth: usize) -> Result<(), String> {
    if depth > 8 {
        return Err("nested too deeply".to_owned());
    }
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let flush_word = |words: &mut Vec<String>, word: &mut String, in_word: &mut bool| {
        if *in_word {
            words.push(std::mem::take(word));
            *in_word = false;
        }
    };
    // Commands of this level; those inside substitutions go to `out` first.
    let mut direct: Vec<Vec<String>> = Vec::new();
    let flush_cmd = |out: &mut Vec<Vec<String>>, words: &mut Vec<String>| {
        if !words.is_empty() {
            out.push(std::mem::take(words));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                if let Some(&n) = chars.get(i + 1) {
                    if n != '\n' {
                        word.push(n);
                        in_word = true;
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '\'' => {
                let end = chars[i + 1..]
                    .iter()
                    .position(|&x| x == '\'')
                    .ok_or("unclosed single quote")?;
                word.extend(&chars[i + 1..i + 1 + end]);
                in_word = true;
                i += end + 2;
            }
            '"' => {
                let mut j = i + 1;
                loop {
                    let Some(&x) = chars.get(j) else {
                        return Err("unclosed double quote".to_owned());
                    };
                    match x {
                        '"' => break,
                        '\\' if j + 1 < chars.len() => {
                            word.push(chars[j + 1]);
                            j += 2;
                        }
                        '$' if chars.get(j + 1) == Some(&'(') => {
                            let (inner, end) = balanced(&chars, j + 1)?;
                            split_into(&inner, out, depth + 1)?;
                            word.push_str("$(…)");
                            j = end + 1;
                        }
                        '`' => {
                            let end = chars[j + 1..]
                                .iter()
                                .position(|&y| y == '`')
                                .ok_or("unclosed backtick")?;
                            let inner: String = chars[j + 1..j + 1 + end].iter().collect();
                            split_into(&inner, out, depth + 1)?;
                            word.push_str("`…`");
                            j += end + 2;
                        }
                        other => {
                            word.push(other);
                            j += 1;
                        }
                    }
                }
                in_word = true;
                i = j + 1;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let (inner, end) = balanced(&chars, i + 1)?;
                split_into(&inner, out, depth + 1)?;
                word.push_str("$(…)");
                in_word = true;
                i = end + 1;
            }
            '`' => {
                let end = chars[i + 1..]
                    .iter()
                    .position(|&y| y == '`')
                    .ok_or("unclosed backtick")?;
                let inner: String = chars[i + 1..i + 1 + end].iter().collect();
                split_into(&inner, out, depth + 1)?;
                word.push_str("`…`");
                in_word = true;
                i += end + 2;
            }
            '(' if !in_word => {
                let (inner, end) = balanced(&chars, i)?;
                flush_cmd(&mut direct, &mut words);
                split_into(&inner, out, depth + 1)?;
                i = end + 1;
            }
            '#' if !in_word => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            // `>&`, `<&` and `&>` are redirections, not separators.
            '&' if (i > 0 && matches!(chars[i - 1], '>' | '<'))
                || chars.get(i + 1) == Some(&'>') =>
            {
                word.push('&');
                in_word = true;
                i += 1;
            }
            // `{`/`}` group commands (inside a word they are ordinary characters).
            ';' | '&' | '|' | '\n' | '{' | '}' | ')' if !(matches!(c, '{' | '}') && in_word) => {
                flush_word(&mut words, &mut word, &mut in_word);
                flush_cmd(&mut direct, &mut words);
                i += 1;
            }
            ' ' | '\t' => {
                flush_word(&mut words, &mut word, &mut in_word);
                i += 1;
            }
            other => {
                word.push(other);
                in_word = true;
                i += 1;
            }
        }
    }
    flush_word(&mut words, &mut word, &mut in_word);
    flush_cmd(&mut direct, &mut words);
    // Commands given to a shell as a string: `sh -c '…'`, `bash -lc '…'`, `eval …`.
    let mut extra = Vec::new();
    for words in &direct {
        let words = strip_wrappers(words);
        let Some(first) = words.first() else { continue };
        let name = program_name(first);
        if matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh") {
            if let Some(pos) = words
                .iter()
                .position(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c'))
                && let Some(script) = words.get(pos + 1)
            {
                extra.push(script.clone());
            }
        } else if name == "eval" {
            extra.push(words[1..].join(" "));
        }
    }
    out.append(&mut direct);
    for script in extra {
        split_into(&script, out, depth + 1)?;
    }
    Ok(())
}

/// The contents of the parenthesised group starting at `open` (`chars[open] == '('`) and the
/// index of its closing parenthesis.
fn balanced(chars: &[char], open: usize) -> Result<(String, usize), String> {
    let mut depth = 0usize;
    let mut i = open;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        match (quote, c) {
            (Some(q), x) if x == q => quote = None,
            (Some('"') | None, '\\') => i += 1,
            (None, '\'' | '"') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth == 0 {
                    return Ok((chars[open + 1..i].iter().collect(), i));
                }
            }
            _ => {}
        }
        i += 1;
    }
    Err("unbalanced parentheses".to_owned())
}

/// The file name of a program word (`/usr/bin/git` → `git`).
fn program_name(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

/// The words without leading `VAR=value` assignments and wrappers that run another command
/// (`env`, `command`, `exec`, `nohup`, `time`, `nice`, `timeout N`, `xargs`, `builtin`).
#[must_use]
pub fn strip_wrappers(words: &[String]) -> &[String] {
    let mut w = words;
    loop {
        let Some(first) = w.first() else { return w };
        if is_assignment(first) {
            w = &w[1..];
            continue;
        }
        match program_name(first) {
            "env" => {
                w = &w[1..];
                while w
                    .first()
                    .is_some_and(|x| x.starts_with('-') || is_assignment(x))
                {
                    w = &w[1..];
                }
            }
            "command" | "builtin" | "exec" | "nohup" | "time" => {
                w = &w[1..];
                while w.first().is_some_and(|x| x.starts_with('-')) {
                    w = &w[1..];
                }
            }
            "nice" | "xargs" | "stdbuf" | "ionice" | "caffeinate" => {
                w = &w[1..];
                while w.first().is_some_and(|x| x.starts_with('-')) {
                    // `nice -n 5`: the option's value too.
                    let takes_value = w[0].len() == 2;
                    w = &w[1..];
                    if takes_value
                        && w.first()
                            .is_some_and(|x| x.chars().all(|c| c.is_ascii_digit()))
                    {
                        w = &w[1..];
                    }
                }
            }
            "timeout" => {
                w = &w[1..];
                while let Some(x) = w.first().filter(|x| x.starts_with('-')) {
                    // `-s SIGNAL` and `-k DURATION` take a value.
                    let skip = if x == "-s" || x == "-k" { 2 } else { 1 };
                    w = &w[skip.min(w.len())..];
                }
                if !w.is_empty() {
                    w = &w[1..];
                }
            }
            _ => return w,
        }
    }
}

fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
        }
        None => false,
    }
}

/// Why `command` asks even in auto mode, or `None`. Unparseable command lines ask too.
#[must_use]
pub fn always_ask_reason(command: &str) -> Option<String> {
    let commands = match split_commands(command) {
        Ok(c) => c,
        Err(e) => return Some(format!("the command could not be checked ({e})")),
    };
    commands
        .iter()
        .find_map(|words| simple_reason(strip_wrappers(words)))
}

fn has(words: &[String], flag: &str) -> bool {
    words.iter().any(|w| w == flag)
}

/// Short flags combined in one word (`-rf` has `r`).
fn has_short(words: &[String], letter: char) -> bool {
    words.iter().any(|w| {
        w.starts_with('-') && !w.starts_with("--") && w.len() > 1 && w[1..].contains(letter)
    })
}

/// The first word that is not an option, skipping options that take a value.
fn subcommand<'a>(words: &'a [String], with_value: &[&str]) -> Option<(&'a str, &'a [String])> {
    let mut i = 1;
    while i < words.len() {
        let w = words[i].as_str();
        if with_value.contains(&w) {
            i += 2;
            continue;
        }
        if w.starts_with('-') {
            i += 1;
            continue;
        }
        return Some((w, &words[i + 1..]));
    }
    None
}

fn is_temp(path: &str) -> bool {
    let p = Path::new(path);
    let temp = std::env::temp_dir();
    [
        "/tmp/",
        "/private/tmp/",
        "/var/folders/",
        "/private/var/folders/",
    ]
    .iter()
    .any(|t| path.starts_with(t))
        || (p.is_absolute() && crate::policy::is_within(p, &temp) && p != temp)
}

#[allow(clippy::too_many_lines)] // one arm per command family
fn simple_reason(words: &[String]) -> Option<String> {
    let first = words.first()?;
    let name = program_name(first);
    let ask = |what: &str| {
        Some(format!(
            "{what} always asks (outward-facing or destructive)"
        ))
    };
    match name {
        "sudo" | "su" | "doas" | "pkexec" => ask("running as another user"),
        "ssh" | "scp" | "sftp" | "mosh" | "telnet" | "ftp" | "shutdown" | "reboot" | "halt"
        | "poweroff" => ask(name),
        "rsync"
            if words[1..].iter().any(|w| {
                !w.starts_with('-') && w.split('/').next().is_some_and(|h| h.contains(':'))
            }) =>
        {
            ask("rsync to another machine")
        }
        "mail" | "mailx" | "sendmail" | "mutt" | "msmtp" => ask("sending mail"),
        n if n.starts_with("mkfs") => ask(n),
        "dd" if words.iter().any(|w| w.starts_with("of=/dev/")) => ask("dd to a device"),
        "rm" => {
            let recursive =
                has(words, "--recursive") || has_short(words, 'r') || has_short(words, 'R');
            let targets: Vec<&String> = words[1..].iter().filter(|w| !w.starts_with('-')).collect();
            (recursive && targets.iter().any(|t| !is_temp(t))).then(|| {
                "rm -r outside temp always asks (outward-facing or destructive)".to_owned()
            })
        }
        "git" => {
            let (sub, rest) = subcommand(
                words,
                &["-C", "-c", "--git-dir", "--work-tree", "--namespace"],
            )?;
            match sub {
                "push" => ask("git push"),
                "reset" if has(rest, "--hard") => ask("git reset --hard"),
                "clean" if has_short(rest, 'f') || has(rest, "--force") => ask("git clean -f"),
                "send-email" => ask("git send-email"),
                _ => None,
            }
        }
        "gh" => {
            let (sub, rest) = subcommand(words, &["-R", "--repo"])?;
            let action = rest
                .iter()
                .find(|w| !w.starts_with('-'))
                .map(String::as_str);
            match (sub, action) {
                ("pr", Some("create" | "merge" | "close" | "comment" | "review" | "edit"))
                | ("issue", Some("create" | "close" | "comment" | "edit" | "delete"))
                | ("release", Some("create" | "delete" | "upload" | "edit"))
                | ("repo", Some("create" | "delete" | "fork" | "edit" | "archive"))
                | ("workflow", Some("run" | "enable" | "disable"))
                | ("secret" | "variable", Some("set" | "delete")) => {
                    ask(&format!("gh {sub} {}", action.unwrap_or_default()))
                }
                ("api", _) => ask("gh api"),
                _ => None,
            }
        }
        "npm" | "pnpm" | "yarn" | "bun" => {
            let (sub, _) = subcommand(words, &[])?;
            matches!(
                sub,
                "publish" | "unpublish" | "deprecate" | "owner" | "dist-tag"
            )
            .then(|| format!("{name} {sub} always asks (outward-facing or destructive)"))
        }
        "cargo" => {
            let (sub, _) = subcommand(words, &["--config", "-Z"])?;
            matches!(sub, "publish" | "yank" | "owner" | "login")
                .then(|| format!("cargo {sub} always asks (outward-facing or destructive)"))
        }
        "twine" | "gem" | "poetry" | "flit" | "hatch" | "uv" => {
            let (sub, _) = subcommand(words, &[])?;
            matches!(sub, "upload" | "push" | "publish")
                .then(|| format!("{name} {sub} always asks (outward-facing or destructive)"))
        }
        "docker" | "podman" => {
            let (sub, _) = subcommand(words, &["-H", "--host", "--context", "--config"])?;
            matches!(sub, "push" | "login")
                .then(|| format!("{name} {sub} always asks (outward-facing or destructive)"))
        }
        "kubectl" | "oc" => {
            let (sub, _) = subcommand(words, &["-n", "--namespace", "--context", "--kubeconfig"])?;
            matches!(
                sub,
                "apply"
                    | "delete"
                    | "create"
                    | "replace"
                    | "patch"
                    | "edit"
                    | "scale"
                    | "rollout"
                    | "drain"
                    | "cordon"
                    | "taint"
                    | "exec"
                    | "run"
                    | "set"
                    | "label"
                    | "annotate"
            )
            .then(|| format!("{name} {sub} always asks (outward-facing or destructive)"))
        }
        "helm" => {
            let (sub, _) = subcommand(words, &["-n", "--namespace", "--kube-context"])?;
            matches!(
                sub,
                "install" | "upgrade" | "uninstall" | "delete" | "rollback" | "push"
            )
            .then(|| format!("helm {sub} always asks (outward-facing or destructive)"))
        }
        "terraform" | "tofu" | "pulumi" => {
            let (sub, _) = subcommand(words, &["-chdir", "--cwd", "-C"])?;
            matches!(
                sub,
                "apply" | "destroy" | "import" | "up" | "taint" | "state"
            )
            .then(|| format!("{name} {sub} always asks (outward-facing or destructive)"))
        }
        "aws" | "az" | "gcloud" | "doctl" | "heroku" | "vercel" | "netlify" | "fly" | "flyctl"
        | "wrangler" | "firebase" | "eb" | "serverless" | "sls" | "ansible-playbook" => {
            ask(&format!("{name} (cloud and deploy tools)"))
        }
        "mvn" | "gradle" | "./gradlew" | "gradlew"
            if words.iter().any(|w| w == "deploy" || w == "publish") =>
        {
            ask(&format!("{name} deploy"))
        }
        "dotnet" if words.iter().any(|w| w == "push") => ask("dotnet nuget push"),
        "curl" => {
            let sends = words.iter().enumerate().any(|(i, w)| {
                let method = if w == "-X" || w == "--request" {
                    words.get(i + 1).map(String::as_str)
                } else {
                    w.strip_prefix("-X")
                        .or_else(|| w.strip_prefix("--request="))
                };
                method.is_some_and(|m| {
                    matches!(
                        m.to_ascii_uppercase().as_str(),
                        "POST" | "PUT" | "DELETE" | "PATCH"
                    )
                }) || w.starts_with("--data")
                    || w == "-d"
                    || (w.starts_with("-d") && !w.starts_with("--"))
                    || w == "-F"
                    || w.starts_with("--form")
                    || w == "-T"
                    || w == "--upload-file"
                    || w == "--json"
            });
            sends
                .then(|| "curl sending data always asks (outward-facing or destructive)".to_owned())
        }
        "wget" => words
            .iter()
            .any(|w| {
                w.starts_with("--post") || w.starts_with("--method") || w.starts_with("--body")
            })
            .then(|| "wget sending data always asks (outward-facing or destructive)".to_owned()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn words(cmds: &[&[&str]]) -> Vec<Vec<String>> {
        cmds.iter()
            .map(|c| c.iter().map(|w| (*w).to_owned()).collect())
            .collect()
    }

    #[test]
    fn splitting_handles_quotes_operators_and_substitutions() {
        assert_eq!(
            split_commands("a 'b c' \"d\\\"e\" && f|g; h & i\nj").unwrap(),
            words(&[
                &["a", "b c", "d\"e"],
                &["f"],
                &["g"],
                &["h"],
                &["i"],
                &["j"]
            ])
        );
        assert_eq!(
            split_commands("echo $(git push) `rm -rf /x`").unwrap(),
            words(&[
                &["git", "push"],
                &["rm", "-rf", "/x"],
                &["echo", "$(…)", "`…`"]
            ])
        );
        assert_eq!(
            split_commands("(cd x && make) 2>&1 | tee log # done").unwrap(),
            words(&[&["cd", "x"], &["make"], &["2>&1"], &["tee", "log"]])
        );
        assert_eq!(
            split_commands("sh -c 'git push origin'").unwrap(),
            words(&[&["sh", "-c", "git push origin"], &["git", "push", "origin"]])
        );
        assert_eq!(
            split_commands("eval \"ssh host\"").unwrap(),
            words(&[&["eval", "ssh host"], &["ssh", "host"]])
        );
        assert_eq!(
            split_commands("echo \"$(curl -X POST x)\"").unwrap(),
            words(&[&["curl", "-X", "POST", "x"], &["echo", "$(…)"]])
        );
        assert_eq!(
            split_commands("{ a; b; }").unwrap(),
            words(&[&["a"], &["b"]])
        );
        assert_eq!(split_commands("a\\\nb").unwrap(), words(&[&["ab"]]));
        assert_eq!(
            split_commands("ls &>/dev/null").unwrap(),
            words(&[&["ls", "&>/dev/null"]])
        );
        for bad in ["echo 'x", "echo \"x", "echo $(x", "echo `x", "(a"] {
            assert!(split_commands(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn wrappers_are_stripped() {
        let w = |s: &str| split_commands(s).unwrap().remove(0);
        assert_eq!(
            strip_wrappers(&w("A=1 B=2 env -i C=3 nohup git push")),
            w("git push")
        );
        assert_eq!(strip_wrappers(&w("timeout -s KILL 10 ssh h")), w("ssh h"));
        assert_eq!(strip_wrappers(&w("nice -n 5 rm -rf x")), w("rm -rf x"));
        assert_eq!(strip_wrappers(&w("xargs -0 rm -r")), w("rm -r"));
        assert_eq!(strip_wrappers(&w("A=1")), &[] as &[String]);
    }

    #[test]
    fn the_always_ask_list() {
        for cmd in [
            "git push",
            "git -C repo push --force",
            "git reset --hard HEAD~1",
            "git clean -fdx",
            "rm -rf src",
            "rm -r -- build",
            "/bin/rm -R ~/x",
            "npm publish",
            "cargo publish --dry-run",
            "twine upload dist/*",
            "docker push img",
            "kubectl -n prod apply -f x.yaml",
            "helm upgrade x y",
            "terraform apply",
            "aws s3 ls",
            "curl -X POST https://x",
            "curl --request=DELETE https://x",
            "curl -d a=1 https://x",
            "curl --data-binary @f https://x",
            "curl -XPUT https://x",
            "wget --post-data=x https://x",
            "ssh host",
            "scp a host:b",
            "rsync -a dir host:dir",
            "gh pr create --fill",
            "gh pr merge 3",
            "gh -R o/r release create v1",
            "gh api repos/x",
            "sudo make install",
            "mail -s hi a@b",
            "make && git push",
            "echo $(git push)",
            "bash -lc 'git push'",
            "env FOO=1 git push",
            "echo 'unclosed",
        ] {
            assert!(always_ask_reason(cmd).is_some(), "{cmd} should ask");
        }
        for cmd in [
            "git status",
            "git commit -m 'push it'",
            "git log --grep push",
            "echo git push",
            "rm file.txt",
            "rm -f a b",
            "rm -rf /tmp/build",
            "cargo test",
            "cargo build --release",
            "npm install",
            "npm run build",
            "curl https://crates.io",
            "curl -o out https://x",
            "docker build .",
            "kubectl get pods",
            "rsync -a a/ b/",
            "gh pr view 3",
            "gh pr list",
            "ls -la | grep x",
        ] {
            assert_eq!(always_ask_reason(cmd), None, "{cmd} should not ask");
        }
        assert_eq!(
            always_ask_reason("git push").unwrap(),
            "git push always asks (outward-facing or destructive)"
        );
    }

    #[test]
    fn excluded_commands() {
        let p = vec![
            "docker:*".to_owned(),
            "npm run build".to_owned(),
            "make test:*".to_owned(),
        ];
        assert!(is_excluded("docker compose up", &p));
        assert!(is_excluded("cd x && /usr/local/bin/docker ps", &p));
        assert!(is_excluded("npm run build", &p));
        assert!(!is_excluded("npm run build:prod", &p));
        assert!(is_excluded("make test unit", &p));
        assert!(!is_excluded("make", &p));
        assert!(!is_excluded("dockerd", &p));
        assert!(!is_excluded("docker", &[]));
        assert!(!is_excluded("echo 'x", &p));
    }

    fn config(enabled: bool, fail_closed: bool) -> SandboxConfig {
        SandboxConfig {
            enabled,
            fail_closed,
            ..SandboxConfig::default()
        }
    }

    fn available() -> SandboxStatus {
        SandboxStatus::Available {
            mechanism: "seatbelt".into(),
        }
    }

    fn unavailable() -> SandboxStatus {
        SandboxStatus::Unavailable {
            reason: "no bwrap".into(),
        }
    }

    #[test]
    fn run_modes() {
        assert_eq!(
            run_mode(&config(false, true), Some(true), &available()),
            RunMode::Off
        );
        assert_eq!(
            run_mode(&config(true, true), Some(false), &available()),
            RunMode::Off
        );
        assert_eq!(
            run_mode(&config(true, true), None, &available()),
            RunMode::Sandboxed
        );
        assert_eq!(
            run_mode(&config(true, true), None, &unavailable()),
            RunMode::AskFirst {
                reason: "no bwrap".into()
            }
        );
        assert!(matches!(
            run_mode(&config(true, false), None, &unavailable()),
            RunMode::Unconfined { .. }
        ));
        assert!(auto_mode_available(&config(true, true), None, &available()).is_ok());
        for (c, s) in [
            (config(false, true), available()),
            (config(true, true), unavailable()),
            (config(true, false), unavailable()),
        ] {
            let e = auto_mode_available(&c, None, &s).unwrap_err();
            assert!(e.starts_with("auto mode needs the sandbox"), "{e}");
        }
    }

    #[test]
    fn bash_verdicts() {
        let root = Path::new("/w/app");
        let call = |command: &'static str, cwd: &'static str| BashCall {
            command,
            cwd: Path::new(cwd),
            project_root: root,
        };
        let sandboxed = RunMode::Sandboxed;
        let excluded = vec!["docker:*".to_owned()];
        let auto = AutoAllow {
            auto_mode: true,
            auto_allow_bash_if_sandboxed: false,
            run_mode: &sandboxed,
            excluded: &excluded,
        };
        assert_eq!(
            bash_verdict(&call("cargo test", "/w/app/src"), &auto),
            BashVerdict::RunSandboxed
        );
        assert!(matches!(
            bash_verdict(&call("git push", "/w/app"), &auto),
            BashVerdict::Ask(_)
        ));
        assert!(
            matches!(bash_verdict(&call("ls", "/w/other"), &auto), BashVerdict::Ask(r) if r.contains("outside the project"))
        );
        assert!(
            matches!(bash_verdict(&call("docker ps", "/w/app"), &auto), BashVerdict::Ask(r) if r.contains("excludedCommands"))
        );
        let neither = AutoAllow {
            auto_mode: false,
            ..auto
        };
        assert_eq!(
            bash_verdict(&call("ls", "/w/app"), &neither),
            BashVerdict::NotApplicable
        );
        let setting = AutoAllow {
            auto_allow_bash_if_sandboxed: true,
            ..neither
        };
        assert_eq!(
            bash_verdict(&call("ls", "/w/app"), &setting),
            BashVerdict::RunSandboxed
        );
        for mode in [
            RunMode::Off,
            RunMode::AskFirst { reason: "r".into() },
            RunMode::Unconfined {
                warning: "w".into(),
            },
        ] {
            let a = AutoAllow {
                run_mode: &mode,
                ..auto
            };
            assert!(matches!(
                bash_verdict(&call("ls", "/w/app"), &a),
                BashVerdict::Ask(_)
            ));
        }
    }
}
