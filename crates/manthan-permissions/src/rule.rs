//! Rule syntax (`docs/specs/agent-interfaces.md` § Rule syntax): parsing and compiled forms.

use std::path::{Path, PathBuf};

use crate::paths::PathPattern;
use crate::shell::Word;
use crate::{PermissionError, Rule};

/// Which tool calls a rule is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ToolSel {
    /// `Bash`.
    Bash,
    /// `Read`: with a path, every read-access target; bare, the `read` tool.
    Read,
    /// `Edit`: with a path, every write-access target; bare, the `edit` and `write` tools.
    Edit,
    /// `Write`: like `Edit` with a path; bare, the `write` tool.
    Write,
    /// `Glob`, `Grep`: with a path, that tool's search roots.
    Glob,
    /// See [`ToolSel::Glob`].
    Grep,
    /// `WebFetch`. Its `domain:` rules cover every tool that reaches a URL.
    WebFetch,
    /// `WebSearch`: with `domain:`, the search provider's host.
    WebSearch,
    /// `Browser`: with `domain:`, the pages browser control navigates to.
    Browser,
    /// `mcp__<server>__<tool>`, or `mcp__<server>` (and `mcp__<server>__*`) for every tool of
    /// the server. Names compare exactly.
    Mcp {
        /// Server name.
        server: String,
        /// Tool name; `None` = every tool of the server.
        tool: Option<String>,
    },
    /// Any other tool, by normalised name.
    Other(String),
}

/// The rule name for `domain:` rules of a tool that reaches URLs.
pub(crate) fn url_rule_name(tool: &str) -> &'static str {
    match normalize_tool(tool).as_str() {
        "websearch" => "WebSearch",
        "browser" => "Browser",
        _ => "WebFetch",
    }
}

/// `true` for MCP tool names (`mcp__<server>__<tool>`).
pub(crate) fn is_mcp_tool(name: &str) -> bool {
    split_mcp(name).is_some_and(|(_, tool)| tool.is_some())
}

/// `mcp__server__tool` → (`server`, `Some("tool")`); `mcp__server` → (`server`, `None`).
fn split_mcp(name: &str) -> Option<(&str, Option<&str>)> {
    let rest = name.strip_prefix("mcp__")?;
    let (server, tool) = match rest.split_once("__") {
        Some((s, t)) => (s, Some(t)),
        None => (rest, None),
    };
    if server.is_empty() || tool.is_some_and(str::is_empty) {
        return None;
    }
    Some((server, tool))
}

/// Normalises a tool name: lower case, `_` and `-` removed (`web_fetch` = `WebFetch`).
pub(crate) fn normalize_tool(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

impl ToolSel {
    fn from_name(name: &str) -> Self {
        if let Some((server, tool)) = split_mcp(name) {
            return Self::Mcp {
                server: server.to_owned(),
                tool: tool.filter(|t| *t != "*").map(str::to_owned),
            };
        }
        match normalize_tool(name).as_str() {
            "bash" => Self::Bash,
            "read" => Self::Read,
            "edit" => Self::Edit,
            "write" => Self::Write,
            "glob" => Self::Glob,
            "grep" => Self::Grep,
            "webfetch" => Self::WebFetch,
            "websearch" => Self::WebSearch,
            "browser" => Self::Browser,
            other => Self::Other(other.to_owned()),
        }
    }

    /// Does a bare rule of this tool cover a call of `tool`?
    pub(crate) fn covers_tool(&self, tool: &str) -> bool {
        if let Self::Mcp { server, tool: want } = self {
            return split_mcp(tool).is_some_and(|(s, t)| {
                s == server && t.is_some() && (want.is_none() || t == want.as_deref())
            });
        }
        if split_mcp(tool).is_some() {
            // Only `mcp__...` rules name MCP tools.
            return false;
        }
        let t = normalize_tool(tool);
        match self {
            Self::Mcp { .. } => false,
            Self::Bash => t == "bash",
            // The language server only reads; a rename changes files like an edit does.
            Self::Read => t == "read" || t == "lsp",
            Self::Edit => {
                t == "edit" || t == "write" || t == "notebookedit" || t == "lsprename"
            }
            Self::Write => t == "write",
            Self::Glob => t == "glob",
            Self::Grep => t == "grep",
            Self::WebFetch => t == "webfetch",
            Self::WebSearch => t == "websearch",
            Self::Browser => t == "browser",
            Self::Other(name) => *name == t,
        }
    }

    /// Does a `domain:` rule of this tool cover a URL call of `tool`?
    pub(crate) fn covers_url_tool(&self, tool: &str) -> bool {
        matches!(self, Self::WebFetch) || self.covers_tool(tool)
    }
}

/// The part in parentheses.
#[derive(Debug, Clone)]
pub(crate) enum Spec {
    /// No specifier: every call of the tool.
    Any,
    /// `Bash(npm test)` / `Bash(npm test:*)`.
    Command(CommandPattern),
    /// `Edit(src/**)`.
    Path(PathPattern),
    /// `WebFetch(domain:example.org)` / `domain:*.example.org`.
    Domain {
        /// Host, lower case, no trailing dot.
        host: String,
        /// `*.` prefix: the host and its subdomains.
        subdomains: bool,
    },
}

/// A rule ready to match.
#[derive(Debug, Clone)]
pub(crate) struct CompiledRule {
    /// The rule as configured.
    pub rule: Rule,
    /// Tool part.
    pub tool: ToolSel,
    /// Specifier.
    pub spec: Spec,
}

/// Context for compiling path rules.
pub(crate) struct CompileCtx<'a> {
    /// Project root forms.
    pub roots: &'a [PathBuf],
    /// User home.
    pub home: Option<&'a Path>,
    /// Resolve symlinks in the literal start of path patterns.
    pub follow: bool,
}

impl CompiledRule {
    /// Parses and compiles one rule.
    pub(crate) fn compile(rule: Rule, ctx: &CompileCtx<'_>) -> Result<Self, PermissionError> {
        let invalid = |message: &str| PermissionError::InvalidRule {
            pattern: rule.pattern.clone(),
            message: message.to_owned(),
        };
        let text = rule.pattern.trim();
        let (name, spec) = match text.find('(') {
            None => (text, None),
            Some(open) => {
                let Some(inner) = text[open + 1..].strip_suffix(')') else {
                    return Err(invalid("missing closing parenthesis"));
                };
                (&text[..open], Some(inner))
            }
        };
        if name.starts_with("mcp__") && split_mcp(name).is_none() {
            return Err(invalid(
                "MCP rules are written mcp__<server>__<tool> or mcp__<server>",
            ));
        }
        if name.is_empty()
            || !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            || !name.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || c == '_'
                    || c == '-'
                    || (c == '*' && name.starts_with("mcp__"))
            })
        {
            return Err(invalid(
                "a rule starts with a tool name such as Bash, Read or Edit",
            ));
        }
        let tool = ToolSel::from_name(name);
        let spec = match spec {
            None => Spec::Any,
            Some(s) if s.trim().is_empty() => {
                return Err(invalid(
                    "empty specifier; write the tool name alone to match every call",
                ));
            }
            Some(s) => match &tool {
                ToolSel::Bash => {
                    if s.trim() == "*" {
                        Spec::Any
                    } else {
                        Spec::Command(CommandPattern::parse(s).map_err(|m| invalid(&m))?)
                    }
                }
                ToolSel::Read | ToolSel::Edit | ToolSel::Write | ToolSel::Glob | ToolSel::Grep => {
                    Spec::Path(
                        PathPattern::compile(s, ctx.roots, ctx.home, ctx.follow)
                            .map_err(|m| invalid(&m))?,
                    )
                }
                ToolSel::WebFetch | ToolSel::WebSearch | ToolSel::Browser => {
                    let Some(host) = s.trim().strip_prefix("domain:") else {
                        return Err(invalid(&format!(
                            "{name} rules are written {name}(domain:example.org)"
                        )));
                    };
                    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
                    let (host, subdomains) = match host.strip_prefix("*.") {
                        Some(h) => (h.to_owned(), true),
                        None => (host, false),
                    };
                    if host.is_empty()
                        || (host.contains(['/', '*', ' ', ':']) && !host.starts_with('['))
                    {
                        return Err(invalid("not a host name"));
                    }
                    // The form URLs are compared in: IDNA (`bücher.de` is
                    // `xn--bcher-kva.de`), IPv4 in dotted decimal (`0x7f.1` is `127.0.0.1`).
                    let host = match url::Host::parse(&host) {
                        Ok(url::Host::Domain(d)) => d.trim_end_matches('.').to_owned(),
                        Ok(ip) => ip.to_string(),
                        Err(_) => return Err(invalid("not a host name")),
                    };
                    Spec::Domain { host, subdomains }
                }
                ToolSel::Other(_) | ToolSel::Mcp { .. } => {
                    return Err(invalid(
                        "this tool takes no specifier; write its name alone",
                    ));
                }
            },
        };
        Ok(Self { rule, tool, spec })
    }

    /// Is this a path rule that applies to `access`?
    pub(crate) fn path_pattern_for(&self, write: bool, deny_side: bool) -> Option<&PathPattern> {
        let Spec::Path(p) = &self.spec else {
            return None;
        };
        let applies = match self.tool {
            // A denied read also stops writes (an edit shows the old content).
            ToolSel::Read => !write || deny_side,
            ToolSel::Edit | ToolSel::Write => write,
            _ => false,
        };
        applies.then_some(p)
    }
}

/// `Bash(...)` specifier: tokens and whether more arguments may follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandPattern {
    /// Words, quotes removed.
    pub tokens: Vec<String>,
    /// Written with a trailing `:*`.
    pub prefix: bool,
}

/// How sure a match is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Match {
    /// Does not match.
    No,
    /// Might match once variables, substitutions or globs expand.
    Maybe,
    /// Matches.
    Yes,
}

impl CommandPattern {
    /// Parses a `Bash(...)` specifier (`npm test`, `npm test:*`).
    pub(crate) fn parse(spec: &str) -> Result<Self, String> {
        let spec = spec.trim();
        let (body, prefix) = match spec.strip_suffix(":*") {
            Some(b) => (b, true),
            None => (spec, false),
        };
        let tokens = split_words(body)?;
        if tokens.is_empty() {
            return Err("empty command".to_owned());
        }
        if tokens.iter().any(|t| t.contains('*')) {
            return Err("only a trailing :* is supported as a wildcard".to_owned());
        }
        Ok(Self { tokens, prefix })
    }

    /// Strict match for allow rules: the words in order, the program name exactly, every
    /// word known.
    pub(crate) fn allows(&self, words: &[Word]) -> bool {
        if words.len() < self.tokens.len() || (!self.prefix && words.len() != self.tokens.len()) {
            return false;
        }
        self.tokens
            .iter()
            .zip(words)
            .all(|(t, w)| w.lit() == Some(t.as_str()))
    }

    /// Wide match for deny and ask rules. The program name matches by base name and
    /// ignoring case (`/bin/RM` runs `rm` on macOS); short flag clusters are split and flags
    /// compared as a set (`rm -fr` = `rm -r -f`); the rule's other words must appear in order
    /// among the command's. A word that is not known makes the result at least `Maybe`.
    pub(crate) fn denies(&self, words: &[Word]) -> Match {
        let Some(name) = words.first() else {
            return Match::No;
        };
        let rule_name = self.tokens[0].as_str();
        let mut sure = true;
        match name {
            Word::Lit(n) => {
                if !program_matches(n, rule_name) {
                    return Match::No;
                }
            }
            Word::Glob { pattern, .. } => {
                let base = pattern.rsplit('/').next().unwrap_or(pattern);
                match crate::paths::shell_glob(base) {
                    Some(g) if g.is_match(rule_name) => sure = false,
                    Some(_) => return Match::No,
                    None => sure = false,
                }
            }
            Word::Dyn(_) => sure = false,
        }
        let args = &words[1..];
        if args.iter().any(|w| w.lit().is_none()) {
            sure = false;
        }
        let (want_flags, want_pos) = split_flags(self.tokens[1..].iter().map(String::as_str), true);
        let known: Vec<&str> = args.iter().filter_map(Word::lit).collect();
        let (have_flags, have_pos) = split_flags(known.iter().copied(), false);
        let flags_ok = want_flags.iter().all(|f| have_flags.contains(f));
        let pos_ok = is_subsequence(&want_pos, &have_pos);
        let exact_ok = self.prefix || {
            let (norm, _) = split_flags(known.iter().copied(), true);
            norm.iter().all(|f| want_flags.contains(f)) && want_pos.len() == have_pos.len()
        };
        // Unknown arguments cannot undo a prefix match the known words already make.
        let name_sure = matches!(name, Word::Lit(_));
        if flags_ok && pos_ok && self.prefix && name_sure {
            return Match::Yes;
        }
        // Unknown words could be the missing flags or arguments.
        match (flags_ok && pos_ok && exact_ok, sure) {
            (true, true) => Match::Yes,
            (false, true) => Match::No,
            (_, false) => Match::Maybe,
        }
    }
}

/// Program names: equal, or equal base name, ignoring ASCII case.
pub(crate) fn program_matches(name: &str, rule_name: &str) -> bool {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let base = base.strip_suffix(".exe").unwrap_or(base);
    name.eq_ignore_ascii_case(rule_name) || base.eq_ignore_ascii_case(rule_name)
}

/// Splits words into a set of flags (short clusters split into single letters, kept whole as
/// well) and the remaining words in order. Everything after `--` is positional.
fn split_flags<'a>(
    words: impl Iterator<Item = &'a str>,
    rule_side: bool,
) -> (Vec<String>, Vec<String>) {
    let mut flags = Vec::new();
    let mut pos = Vec::new();
    let mut end = false;
    for w in words {
        if end {
            pos.push(w.to_owned());
        } else if w == "--" {
            end = true;
        } else if w.starts_with("--") {
            flags.push(w.to_owned());
        } else if w.len() > 1 && w.starts_with('-') {
            // A rule's short cluster (`-rf`) is split; a longer single-dash flag (`-delete`)
            // stays whole. Commands keep both forms.
            let split = !rule_side || w.len() <= 4;
            if !rule_side || !split {
                flags.push(w.to_owned());
            }
            if split {
                for ch in w[1..].chars() {
                    flags.push(format!("-{ch}"));
                }
            }
        } else {
            pos.push(w.to_owned());
        }
    }
    (flags, pos)
}

fn is_subsequence(want: &[String], have: &[String]) -> bool {
    let mut it = have.iter();
    want.iter().all(|w| it.any(|h| h == w))
}

/// Splits a rule's command into words: whitespace separates, `'...'` and `"..."` quote,
/// backslash escapes one character.
pub(crate) fn split_words(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err("unterminated quote".to_owned()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c) => cur.push(c),
                            None => return Err("unterminated quote".to_owned()),
                        },
                        Some(c) => cur.push(c),
                        None => return Err("unterminated quote".to_owned()),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(c) = chars.next() {
                    cur.push(c);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

/// Quotes a word for a rule when needed.
pub(crate) fn quote_word(w: &str) -> String {
    if !w.is_empty()
        && w.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+%@^".contains(c))
    {
        w.to_owned()
    } else {
        format!("'{}'", w.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RuleEffect;
    use crate::RuleSource;

    fn lit(s: &str) -> Vec<Word> {
        split_words(s).unwrap().into_iter().map(Word::Lit).collect()
    }

    fn pat(s: &str) -> CommandPattern {
        CommandPattern::parse(s).unwrap()
    }

    #[test]
    fn bare_rules_cover_the_tools_of_their_kind() {
        let covers = |rule: &str, tool: &str| ToolSel::from_name(rule).covers_tool(tool);
        for tool in ["edit", "write", "notebook_edit", "lsp_rename", "LspRename"] {
            assert!(covers("Edit", tool), "Edit covers {tool}");
        }
        for tool in ["read", "lsp", "Lsp"] {
            assert!(covers("Read", tool), "Read covers {tool}");
        }
        // Each the other way round, and the narrower rules, stay as they were.
        assert!(!covers("Read", "lsp_rename"));
        assert!(!covers("Edit", "lsp"));
        assert!(!covers("Edit", "read"));
        assert!(!covers("Write", "lsp_rename"));
        assert!(!covers("Lsp", "lsp_rename"));
        assert!(covers("Lsp", "lsp"));
        assert!(covers("LspRename", "lsp_rename"));
        assert!(!covers("Read", "grep"));
        // A built-in rule never names an MCP tool, whatever its name.
        assert!(!covers("Read", "mcp__lsp__lsp"));
        assert!(!covers("Edit", "mcp__x__lsp_rename"));
    }

    #[test]
    fn parses_rules() {
        let ctx = CompileCtx {
            roots: &[PathBuf::from("/p")],
            home: Some(Path::new("/h")),
            follow: false,
        };
        let ok = [
            "Bash",
            "bash",
            "Bash(npm test)",
            "Bash(npm test:*)",
            "Bash(*)",
            "Edit(src/**)",
            "Read(./.env)",
            "WebFetch(domain:example.org)",
            "WebFetch(domain:*.example.org)",
            "Glob",
            "Todo",
            "mcp__github__create_issue",
            "Write(~/x)",
            "Read(//etc/**)",
            "Bash(echo 'a b')",
        ];
        for p in ok {
            let r = Rule {
                pattern: p.to_owned(),
                effect: RuleEffect::Allow,
                source: RuleSource::User,
            };
            assert!(CompiledRule::compile(r, &ctx).is_ok(), "{p}");
        }
        let bad = [
            "",
            "Bash(",
            "Bash()",
            "(x)",
            "1Bash",
            "Bash(npm *test)",
            "WebFetch(example.org)",
            "Todo(x)",
            "Bash('unterminated)",
            "Read(src/[)",
            "WebFetch(domain:)",
        ];
        for p in bad {
            let r = Rule {
                pattern: p.to_owned(),
                effect: RuleEffect::Allow,
                source: RuleSource::User,
            };
            assert!(CompiledRule::compile(r, &ctx).is_err(), "{p}");
        }
    }

    #[test]
    fn allow_matching_is_strict() {
        let cases: &[(&str, &str, bool)] = &[
            ("npm test", "npm test", true),
            ("npm test", "npm  test", true),
            ("npm test", "npm test x", false),
            ("npm test:*", "npm test x", true),
            ("npm test:*", "npm test", true),
            ("npm test:*", "npm testx", false),
            ("npm test:*", "/usr/bin/npm test", false),
            ("npm test:*", "NPM test", false),
            ("git status", "git status", true),
            ("echo 'a b'", "echo 'a b'", true),
            ("echo 'a b'", "echo a b", false),
        ];
        for (rule, cmd, want) in cases {
            assert_eq!(pat(rule).allows(&lit(cmd)), *want, "{rule} vs {cmd}");
        }
    }

    #[test]
    fn deny_matching_is_wide() {
        let cases: &[(&str, &str, Match)] = &[
            ("rm:*", "rm x", Match::Yes),
            ("rm:*", "/bin/rm x", Match::Yes),
            ("rm:*", "RM x", Match::Yes),
            ("rm:*", "rmdir x", Match::No),
            ("rm -rf:*", "rm -fr /", Match::Yes),
            ("rm -rf:*", "rm -r -f /", Match::Yes),
            ("rm -rf:*", "rm -r -v -f /", Match::Yes),
            ("rm -rf:*", "rm -r /", Match::No),
            ("git push:*", "git -C . push", Match::Yes),
            ("git push:*", "git push origin main --force", Match::Yes),
            ("git push --force:*", "git push origin --force", Match::Yes),
            ("git push --force:*", "git push origin", Match::No),
            ("git push", "git push", Match::Yes),
            ("git push", "git push origin", Match::No),
            ("git push:*", "git pull", Match::No),
        ];
        for (rule, cmd, want) in cases {
            assert_eq!(pat(rule).denies(&lit(cmd)), *want, "{rule} vs {cmd}");
        }
        let dynamic = vec![Word::Lit("git".into()), Word::Dyn("$X".into())];
        assert_eq!(pat("git push:*").denies(&dynamic), Match::Maybe);
        let dyn_arg = vec![Word::Lit("rm".into()), Word::Dyn("$X".into())];
        assert_eq!(pat("rm:*").denies(&dyn_arg), Match::Yes);
        assert_eq!(pat("rm x").denies(&dyn_arg), Match::Maybe);
        let dyn_name = vec![Word::Dyn("$X".into()), Word::Lit("-rf".into())];
        assert_eq!(pat("rm:*").denies(&dyn_name), Match::Maybe);
        let glob_name = vec![
            Word::Glob {
                pattern: "/bin/r?".into(),
                text: "/bin/r?".into(),
            },
            Word::Lit("x".into()),
        ];
        assert_eq!(pat("rm:*").denies(&glob_name), Match::Maybe);
    }

    #[test]
    fn quotes_words() {
        assert_eq!(quote_word("npm"), "npm");
        assert_eq!(quote_word("a b"), "'a b'");
        assert_eq!(quote_word("it's"), "'it'\\''s'");
        assert_eq!(split_words(&quote_word("it's")).unwrap(), ["it's"]);
    }
}
