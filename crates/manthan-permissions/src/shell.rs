//! Shell command parsing with tree-sitter-bash (ADR-0018).
//!
//! [`parse`] turns a command line into the simple commands it runs: every command of
//! `a && b | c ; d`, of subshells, `{ ...; }` groups, `if`/`for`/`while` bodies, function bodies,
//! `$(...)`, backticks and `<(...)`. Each comes with its words (quotes removed, escapes applied,
//! `~` and `$HOME` expanded; anything else that expands is [`Word::Dyn`]), its env-prefix
//! assignments, its redirections and the directories it may run in (`cd` is followed). Anything
//! the grammar does not accept is reported as an error, which the engine turns into "ask".

use std::cell::Cell;
use std::path::{Path, PathBuf};

use tree_sitter::{Node, Parser};

/// Longer command lines are not parsed (the engine asks).
pub(crate) const MAX_COMMAND_BYTES: usize = 64 * 1024;
/// Deepest nesting of `sh -c` / `eval` strings that is followed.
pub(crate) const MAX_DEPTH: usize = 6;
/// More possible working directories than this make the directory unknown.
const MAX_CWDS: usize = 8;
/// Deepest syntax nesting (subshells, substitutions, lists, words) that is walked; deeper
/// input is not understood (the engine asks) instead of overflowing the stack.
pub(crate) const MAX_NESTING: usize = 200;

/// One shell word after quote removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Word {
    /// Fully known text.
    Lit(String),
    /// Known text with unquoted glob characters; `pattern` escapes the quoted parts.
    Glob {
        /// Glob pattern (globset syntax, backslash escapes).
        pattern: String,
        /// The text as written, for messages.
        text: String,
    },
    /// Depends on a variable, a substitution, brace expansion or similar.
    Dyn(String),
}

impl Word {
    /// The literal text, if fully known.
    pub(crate) fn lit(&self) -> Option<&str> {
        match self {
            Word::Lit(s) => Some(s),
            _ => None,
        }
    }

    /// The text for messages.
    pub(crate) fn display(&self) -> &str {
        match self {
            Word::Lit(s) | Word::Dyn(s) => s,
            Word::Glob { text, .. } => text,
        }
    }
}

/// Directories a command may run in. `unknown` means at least one is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CwdSet {
    /// Known candidates (absolute, normalised).
    pub dirs: Vec<PathBuf>,
    /// Some candidate is unknown (`cd "$X"`).
    pub unknown: bool,
}

impl CwdSet {
    /// One known directory.
    pub(crate) fn single(dir: &Path) -> Self {
        Self {
            dirs: vec![crate::paths::normalize(dir)],
            unknown: false,
        }
    }

    fn add(&mut self, dir: PathBuf) {
        if !self.dirs.contains(&dir) {
            self.dirs.push(dir);
        }
        if self.dirs.len() > MAX_CWDS {
            self.unknown = true;
            self.dirs.truncate(MAX_CWDS);
        }
    }
}

/// One redirection target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Redirect {
    /// The file.
    pub target: Word,
    /// Opens it for writing (`>`, `>>`, `&>`, `<>`, `>|`).
    pub write: bool,
}

/// `NAME=value` before a command, or on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Assignment {
    /// Variable name.
    pub name: String,
}

/// What kind of statement a [`RawCommand`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RawKind {
    /// A simple command (possibly only assignments / redirections).
    Simple,
    /// `name() { ... }`: defines a function in the (persistent) shell.
    FunctionDef(String),
    /// Bash evaluates text as arithmetic here (`(( x ))`, `[[ a -eq b ]]`, `${a[i]}`,
    /// `${!x}`, ...). Arithmetic evaluation expands array subscripts inside variable values,
    /// so `x='a[$(rm -rf ~)]'; (( x ))` runs `rm`: what runs cannot be known.
    Evaluates(String),
}

/// One simple command found in the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawCommand {
    /// Source text.
    pub text: String,
    /// Kind.
    pub kind: RawKind,
    /// Env-prefix (or standalone) assignments.
    pub assignments: Vec<Assignment>,
    /// Name and arguments.
    pub words: Vec<Word>,
    /// Redirections that apply to it (its own and those of enclosing statements).
    pub redirects: Vec<Redirect>,
    /// Where it may run.
    pub cwd: CwdSet,
}

/// Result of [`parse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Parsed {
    /// The commands, in source order.
    pub commands: Vec<RawCommand>,
    /// Why the line could not be understood (then `commands` is incomplete).
    pub error: Option<String>,
}

/// What `~` and `$HOME` expand to.
#[derive(Debug, Clone, Default)]
pub(crate) struct ShellEnv {
    /// The user's home directory.
    pub home: Option<PathBuf>,
}

/// Parses `command` as bash, starting in `cwd`.
pub(crate) fn parse(command: &str, cwd: &CwdSet, env: &ShellEnv) -> Parsed {
    if command.len() > MAX_COMMAND_BYTES {
        return Parsed {
            commands: Vec::new(),
            error: Some(format!(
                "the command is longer than {MAX_COMMAND_BYTES} bytes"
            )),
        };
    }
    if command.contains('\0') {
        return Parsed {
            commands: Vec::new(),
            error: Some("the command contains a NUL byte".to_owned()),
        };
    }
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_bash::LANGUAGE.into())
        .is_err()
    {
        return Parsed {
            commands: Vec::new(),
            error: Some("the shell grammar failed to load".to_owned()),
        };
    }
    let Some(tree) = parser.parse(command, None) else {
        return Parsed {
            commands: Vec::new(),
            error: Some("the shell parser gave up".to_owned()),
        };
    };
    let root = tree.root_node();
    let mut walker = Walker {
        src: command,
        env,
        out: Vec::new(),
        error: None,
        depth: Cell::new(0),
        too_deep: Cell::new(false),
    };
    if root.has_error() {
        walker.error = Some("the command is not valid shell syntax".to_owned());
    }
    let mut cwd = cwd.clone();
    walker.statement(root, &mut cwd, &[]);
    if let Some(why) = arithmetic_evaluation(root, command) {
        walker.out.push(RawCommand {
            text: command.to_owned(),
            kind: RawKind::Evaluates(why),
            assignments: Vec::new(),
            words: Vec::new(),
            redirects: Vec::new(),
            cwd: cwd.clone(),
        });
    }
    if walker.too_deep.get() {
        walker.error = Some("the command is nested too deeply".to_owned());
    }
    Parsed {
        commands: walker.out,
        error: walker.error,
    }
}

struct Walker<'a> {
    src: &'a str,
    env: &'a ShellEnv,
    out: Vec<RawCommand>,
    error: Option<String>,
    /// Current recursion depth (see [`MAX_NESTING`]).
    depth: Cell<usize>,
    /// [`MAX_NESTING`] was reached somewhere.
    too_deep: Cell<bool>,
}

impl Walker<'_> {
    /// Enters one level of recursion; `false` (and the walk stops there) when too deep.
    fn enter(&self) -> bool {
        if self.depth.get() >= MAX_NESTING {
            self.too_deep.set(true);
            return false;
        }
        self.depth.set(self.depth.get() + 1);
        true
    }

    fn leave(&self) {
        self.depth.set(self.depth.get().saturating_sub(1));
    }

    fn text(&self, node: Node<'_>) -> &str {
        node.utf8_text(self.src.as_bytes()).unwrap_or("")
    }

    fn fail(&mut self, why: &str) {
        if self.error.is_none() {
            self.error = Some(why.to_owned());
        }
    }

    /// Walks a statement-like node in the current scope.
    fn statement(&mut self, node: Node<'_>, cwd: &mut CwdSet, redirects: &[Redirect]) {
        if !self.enter() {
            return;
        }
        self.statement_inner(node, cwd, redirects);
        self.leave();
    }

    fn statement_inner(&mut self, node: Node<'_>, cwd: &mut CwdSet, redirects: &[Redirect]) {
        match node.kind() {
            "comment" | "heredoc_start" | "heredoc_end" | "heredoc_content" => {}
            "ERROR" => self.fail("the command is not valid shell syntax"),
            "command" => self.command(node, cwd, redirects),
            "redirected_statement" => self.redirected(node, cwd, redirects),
            // A redirection on its own, e.g. `$(< file)`, which reads the file.
            "file_redirect" | "heredoc_redirect" | "herestring_redirect" => {
                let mut all = redirects.to_vec();
                let words = self.redirect(node, cwd, &mut all);
                self.out.push(RawCommand {
                    text: self.text(node).to_owned(),
                    kind: RawKind::Simple,
                    assignments: Vec::new(),
                    words,
                    redirects: all,
                    cwd: cwd.clone(),
                });
            }
            "variable_assignment" | "variable_assignments" => {
                let mut assignments = Vec::new();
                self.collect_assignments(node, cwd, &mut assignments);
                self.out.push(RawCommand {
                    text: self.text(node).to_owned(),
                    kind: RawKind::Simple,
                    assignments,
                    words: Vec::new(),
                    redirects: redirects.to_vec(),
                    cwd: cwd.clone(),
                });
            }
            "declaration_command" | "unset_command" => self.declaration(node, cwd, redirects),
            "function_definition" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| self.text(n).to_owned())
                    .unwrap_or_default();
                self.out.push(RawCommand {
                    text: self.text(node).to_owned(),
                    kind: RawKind::FunctionDef(name),
                    assignments: Vec::new(),
                    words: Vec::new(),
                    redirects: redirects.to_vec(),
                    cwd: cwd.clone(),
                });
                if let Some(body) = node.child_by_field_name("body") {
                    let mut inner = cwd.clone();
                    self.statement(body, &mut inner, redirects);
                }
                // Calling the function later may change the directory (`f() { cd x; }; f`).
                cwd.unknown = true;
            }
            "subshell" | "command_substitution" | "process_substitution" => {
                let mut inner = cwd.clone();
                self.children(node, &mut inner, redirects);
            }
            "pipeline" => {
                // Each element runs in its own subshell.
                let mut c = node.walk();
                let kids: Vec<Node<'_>> = node.named_children(&mut c).collect();
                for kid in kids {
                    let mut inner = cwd.clone();
                    self.statement(kid, &mut inner, redirects);
                }
            }
            _ => self.children(node, cwd, redirects),
        }
    }

    fn children(&mut self, node: Node<'_>, cwd: &mut CwdSet, redirects: &[Redirect]) {
        let mut c = node.walk();
        let kids: Vec<Node<'_>> = node.named_children(&mut c).collect();
        for kid in kids {
            self.statement(kid, cwd, redirects);
        }
    }

    /// Finds substitutions inside a word-like node (each runs as its own command).
    fn nested(&mut self, node: Node<'_>, cwd: &CwdSet) {
        if !self.enter() {
            return;
        }
        self.nested_inner(node, cwd);
        self.leave();
    }

    fn nested_inner(&mut self, node: Node<'_>, cwd: &CwdSet) {
        match node.kind() {
            "command_substitution" | "process_substitution" => {
                let mut inner = cwd.clone();
                self.children(node, &mut inner, &[]);
            }
            "ERROR" => self.fail("the command is not valid shell syntax"),
            _ => {
                let mut c = node.walk();
                let kids: Vec<Node<'_>> = node.named_children(&mut c).collect();
                for kid in kids {
                    self.nested(kid, cwd);
                }
            }
        }
    }

    fn collect_assignments(&mut self, node: Node<'_>, cwd: &CwdSet, out: &mut Vec<Assignment>) {
        match node.kind() {
            "variable_assignment" => {
                if let Some(name) = node.child_by_field_name("name") {
                    out.push(Assignment {
                        name: self.text(name).to_owned(),
                    });
                }
                if let Some(value) = node.child_by_field_name("value") {
                    self.nested(value, cwd);
                }
            }
            "variable_assignments" => {
                let mut c = node.walk();
                let kids: Vec<Node<'_>> = node.named_children(&mut c).collect();
                for kid in kids {
                    self.collect_assignments(kid, cwd, out);
                }
            }
            _ => self.nested(node, cwd),
        }
    }

    /// Reads one redirect node. Returns extra words that bash treats as command arguments
    /// (`git push > out --force`: tree-sitter puts `--force` inside the redirect).
    fn redirect(&mut self, node: Node<'_>, cwd: &CwdSet, out: &mut Vec<Redirect>) -> Vec<Word> {
        let mut extra = Vec::new();
        match node.kind() {
            "file_redirect" => {
                let mut op = String::new();
                let mut targets = Vec::new();
                let mut c = node.walk();
                for kid in node.children(&mut c) {
                    if !kid.is_named() {
                        op.push_str(self.text(kid));
                    } else if kid.kind() != "file_descriptor" {
                        targets.push(kid);
                    }
                }
                for t in &targets {
                    self.nested(*t, cwd);
                }
                let mut targets = targets.into_iter();
                if let Some(first) = targets.next() {
                    let word = self.word(first, cwd);
                    let dup = matches!(op.as_str(), ">&" | "<&")
                        && (first.kind() == "number"
                            || word.lit().is_some_and(|s| {
                                s == "-"
                                    || s.trim_end_matches('-')
                                        .chars()
                                        .all(|ch| ch.is_ascii_digit())
                            }));
                    if !dup {
                        let write = op.contains('>');
                        out.push(Redirect {
                            target: word,
                            write,
                        });
                    }
                }
                for t in targets {
                    extra.push(self.word(t, cwd));
                }
            }
            "heredoc_redirect" => {
                let mut c = node.walk();
                let kids: Vec<Node<'_>> = node.named_children(&mut c).collect();
                for kid in kids {
                    match kid.kind() {
                        "file_redirect" | "herestring_redirect" => {
                            extra.extend(self.redirect(kid, cwd, out));
                        }
                        "heredoc_body" => self.nested(kid, cwd),
                        "heredoc_start" | "heredoc_end" => {}
                        // `cat <<EOF | sh`, `<<EOF && x`: a pipeline/statement hangs off the
                        // redirect; walk it as its own statement.
                        _ => {
                            let mut inner = cwd.clone();
                            self.statement(kid, &mut inner, &[]);
                        }
                    }
                }
            }
            _ => self.nested(node, cwd),
        }
        extra
    }

    fn redirected(&mut self, node: Node<'_>, cwd: &mut CwdSet, outer: &[Redirect]) {
        let mut redirects = outer.to_vec();
        let mut extra = Vec::new();
        let mut c = node.walk();
        let mut body = None;
        let kids: Vec<Node<'_>> = node.named_children(&mut c).collect();
        for kid in kids {
            match kid.kind() {
                "file_redirect" | "heredoc_redirect" | "herestring_redirect" => {
                    extra.extend(self.redirect(kid, cwd, &mut redirects));
                }
                _ if body.is_none() => body = Some(kid),
                _ => self.statement(kid, cwd, outer),
            }
        }
        let Some(body) = body else {
            // Only redirections (`> file`): truncates or creates the files.
            self.out.push(RawCommand {
                text: self.text(node).to_owned(),
                kind: RawKind::Simple,
                assignments: Vec::new(),
                words: Vec::new(),
                redirects,
                cwd: cwd.clone(),
            });
            return;
        };
        if body.kind() == "command" {
            self.command_with(body, cwd, &redirects, extra);
        } else {
            if !extra.is_empty() {
                self.fail("words after a redirection of a compound command");
            }
            self.statement(body, cwd, &redirects);
        }
    }

    fn command(&mut self, node: Node<'_>, cwd: &mut CwdSet, redirects: &[Redirect]) {
        self.command_with(node, cwd, redirects, Vec::new());
    }

    fn command_with(
        &mut self,
        node: Node<'_>,
        cwd: &mut CwdSet,
        outer: &[Redirect],
        extra: Vec<Word>,
    ) {
        let mut redirects = outer.to_vec();
        let mut assignments = Vec::new();
        let mut words = Vec::new();
        let mut c = node.walk();
        let kids: Vec<Node<'_>> = node.children(&mut c).collect();
        for kid in kids {
            if !kid.is_named() {
                // `$`, `==`, `=~` tokens inside test-like commands: treat as text.
                let t = self.text(kid);
                if !t.trim().is_empty() {
                    words.push(Word::Lit(t.to_owned()));
                }
                continue;
            }
            match kid.kind() {
                "variable_assignment" => self.collect_assignments(kid, cwd, &mut assignments),
                "file_redirect" | "heredoc_redirect" | "herestring_redirect" => {
                    let more = self.redirect(kid, cwd, &mut redirects);
                    words.extend(more);
                }
                "command_name" => {
                    self.nested(kid, cwd);
                    let mut cc = kid.walk();
                    let inner: Vec<Node<'_>> = kid.named_children(&mut cc).collect();
                    match inner.as_slice() {
                        [one] => words.push(self.word(*one, cwd)),
                        _ => words.push(Word::Dyn(self.text(kid).to_owned())),
                    }
                }
                "subshell" => {
                    let mut inner = cwd.clone();
                    self.children(kid, &mut inner, &[]);
                    words.push(Word::Dyn(self.text(kid).to_owned()));
                }
                "comment" => {}
                _ => {
                    self.nested(kid, cwd);
                    words.push(self.word(kid, cwd));
                }
            }
        }
        words.extend(extra);
        let raw = RawCommand {
            text: self.text(node).to_owned(),
            kind: RawKind::Simple,
            assignments,
            words,
            redirects,
            cwd: cwd.clone(),
        };
        follow_cd(&raw, cwd, self.env);
        self.out.push(raw);
    }

    fn declaration(&mut self, node: Node<'_>, cwd: &mut CwdSet, redirects: &[Redirect]) {
        let mut words = Vec::new();
        let mut assignments = Vec::new();
        let mut c = node.walk();
        let kids: Vec<Node<'_>> = node.children(&mut c).collect();
        for kid in kids {
            if !kid.is_named() {
                let t = self.text(kid);
                if words.is_empty() {
                    words.push(Word::Lit(t.to_owned()));
                }
                continue;
            }
            match kid.kind() {
                "variable_assignment" => {
                    self.collect_assignments(kid, cwd, &mut assignments);
                    words.push(Word::Dyn(self.text(kid).to_owned()));
                }
                "variable_name" => {
                    let t = self.text(kid).to_owned();
                    assignments.push(Assignment { name: t.clone() });
                    words.push(Word::Lit(t));
                }
                _ => {
                    self.nested(kid, cwd);
                    words.push(self.word(kid, cwd));
                }
            }
        }
        self.out.push(RawCommand {
            text: self.text(node).to_owned(),
            kind: RawKind::Simple,
            assignments,
            words,
            redirects: redirects.to_vec(),
            cwd: cwd.clone(),
        });
    }

    /// The value of a word-like node.
    fn word(&self, node: Node<'_>, cwd: &CwdSet) -> Word {
        let text = self.text(node);
        if node.kind() == "word" && matches!(text, "[" | "[[" | "]" | "]]") {
            return Word::Lit(text.to_owned());
        }
        let mut b = WordBuilder::default();
        self.word_into(node, cwd, &mut b, true);
        b.finish(self.text(node))
    }

    fn word_into(&self, node: Node<'_>, cwd: &CwdSet, b: &mut WordBuilder, first: bool) {
        if !self.enter() {
            b.dynamic();
            return;
        }
        self.word_into_inner(node, cwd, b, first);
        self.leave();
    }

    fn word_into_inner(&self, node: Node<'_>, cwd: &CwdSet, b: &mut WordBuilder, first: bool) {
        let text = self.text(node);
        match node.kind() {
            "word" => b.unquoted(text, first, self.env.home.as_deref()),
            "number" => b.literal(text),
            "raw_string" => {
                let inner = text
                    .strip_prefix('\'')
                    .and_then(|t| t.strip_suffix('\''))
                    .unwrap_or(text);
                b.literal(inner);
            }
            "string" => self.string_into(node, cwd, b),
            "concatenation" => {
                let mut c = node.walk();
                let kids: Vec<Node<'_>> = node.children(&mut c).collect();
                let mut pos = node.start_byte();
                let mut is_first = first;
                for kid in kids {
                    if kid.start_byte() > pos {
                        b.dynamic(); // unexpected gap: be safe
                    }
                    self.word_into(kid, cwd, b, is_first);
                    is_first = false;
                    pos = kid.end_byte();
                }
            }
            "simple_expansion" | "expansion" => self.expansion_into(text, cwd, b),
            _ => b.dynamic(),
        }
    }

    fn expansion_into(&self, text: &str, cwd: &CwdSet, b: &mut WordBuilder) {
        let name = text
            .strip_prefix("${")
            .and_then(|t| t.strip_suffix('}'))
            .or_else(|| text.strip_prefix('$'));
        match (name, &self.env.home) {
            (Some("HOME"), Some(home)) => b.literal(&crate::paths::slash_string(home)),
            (Some("PWD"), _) if !cwd.unknown && cwd.dirs.len() == 1 => {
                b.literal(&crate::paths::slash_string(&cwd.dirs[0]));
            }
            _ => b.dynamic(),
        }
    }

    fn string_into(&self, node: Node<'_>, cwd: &CwdSet, b: &mut WordBuilder) {
        // Walk the bytes between the quotes; named children are expansions, gaps are text.
        let start = node.start_byte() + 1;
        let end = node.end_byte().saturating_sub(1).max(start);
        let mut pos = start;
        let mut c = node.walk();
        let kids: Vec<Node<'_>> = node.named_children(&mut c).collect();
        for kid in kids {
            if kid.start_byte() > pos {
                b.literal(&unescape_dquoted(&self.src[pos..kid.start_byte()]));
            }
            match kid.kind() {
                "string_content" => b.literal(&unescape_dquoted(self.text(kid))),
                "simple_expansion" | "expansion" => self.expansion_into(self.text(kid), cwd, b),
                _ => b.dynamic(),
            }
            pos = kid.end_byte();
        }
        if end > pos {
            b.literal(&unescape_dquoted(&self.src[pos..end]));
        }
    }
}

/// Finds the first place where bash would evaluate text that is not a plain number as
/// arithmetic. Walks the whole tree without recursion.
fn arithmetic_evaluation(root: Node<'_>, src: &str) -> Option<String> {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if let Some(why) = evaluates_here(node, src) {
            return Some(why);
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return None;
            }
        }
    }
}

/// Text that is only digits, operators, spaces and parentheses (no names to look up).
fn plain_arithmetic(s: &str) -> bool {
    s.chars()
        .all(|c| c.is_ascii_digit() || c.is_whitespace() || "+-*/%()<>=!&|^~?:,".contains(c))
}

fn unquoted_digits(s: &str) -> bool {
    let s = s.trim_matches(|c| c == '\'' || c == '"');
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn evaluates_here(node: Node<'_>, src: &str) -> Option<String> {
    let text = node.utf8_text(src.as_bytes()).unwrap_or("");
    let why = |what: &str| {
        Some(format!(
            "{what} evaluates `{text}` as arithmetic, which can run commands hidden in variables"
        ))
    };
    match node.kind() {
        "arithmetic_expansion" => {
            let inner = text
                .strip_prefix("$((")
                .and_then(|t| t.strip_suffix("))"))
                .or_else(|| text.strip_prefix("$[").and_then(|t| t.strip_suffix(']')))
                .unwrap_or(text);
            (!plain_arithmetic(inner))
                .then(|| why("`$((...))`"))
                .flatten()
        }
        "c_style_for_statement" => why("`for ((...))`"),
        // `(( x ))` is a compound statement that does not start with `{`.
        "compound_statement" if text.starts_with("((") => {
            let inner = text.trim_start_matches('(').trim_end_matches(')');
            (!plain_arithmetic(inner))
                .then(|| why("`((...))`"))
                .flatten()
        }
        "test_operator" => {
            let op = text;
            let parent = node.parent()?;
            if matches!(op, "-v" | "-R") {
                return why("`[[ -v ]]`");
            }
            if matches!(op, "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge") {
                let operand = |name: &str| {
                    parent
                        .child_by_field_name(name)
                        .is_none_or(|n| unquoted_digits(n.utf8_text(src.as_bytes()).unwrap_or("")))
                };
                if !(operand("left") && operand("right")) {
                    return why("`[[ ... -eq ... ]]`");
                }
            }
            None
        }
        "expansion" => {
            let inner = text
                .strip_prefix("${")
                .and_then(|t| t.strip_suffix('}'))
                .unwrap_or(text);
            if inner.starts_with('!') {
                return why("indirect expansion `${!...}`");
            }
            let inner = inner.strip_prefix('#').unwrap_or(inner);
            let name_len = inner
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(inner.len());
            let rest = &inner[name_len..];
            if let Some(sub) = rest.strip_prefix('[') {
                let index = sub.split(']').next().unwrap_or(sub);
                if !(matches!(index, "@" | "*") || unquoted_digits(index)) {
                    return why("an array subscript");
                }
            } else if let Some(off) = rest.strip_prefix(':')
                && !off.starts_with(['-', '=', '?', '+'])
                && !plain_arithmetic(off)
            {
                return why("a substring offset");
            }
            None
        }
        "subscript" => {
            // `a[i]=x`, `declare a[i]`: the index is arithmetic.
            let index = node
                .child_by_field_name("index")
                .map_or("", |n| n.utf8_text(src.as_bytes()).unwrap_or(""));
            (!(matches!(index, "@" | "*") || unquoted_digits(index)))
                .then(|| why("an array subscript"))
                .flatten()
        }
        _ => None,
    }
}

/// Inside double quotes only `\$ \` \" \\` and `\<newline>` are escapes.
fn unescape_dquoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek() {
                Some('$' | '`' | '"' | '\\') => {
                    out.push(chars.next().unwrap_or('\\'));
                }
                Some('\n') => {
                    chars.next();
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Default)]
struct WordBuilder {
    lit: String,
    pattern: String,
    glob: bool,
    dynamic: bool,
    unquoted: String,
}

impl WordBuilder {
    fn literal(&mut self, s: &str) {
        self.lit.push_str(s);
        self.pattern.push_str(&crate::paths::escape_glob(s));
    }

    fn dynamic(&mut self) {
        self.dynamic = true;
    }

    fn unquoted(&mut self, text: &str, first: bool, home: Option<&Path>) {
        self.unquoted.push_str(text);
        let mut rest = text;
        if first && rest.starts_with('~') {
            let end = rest.find('/').unwrap_or(rest.len());
            if end == 1 {
                match home {
                    Some(h) => self.literal(&crate::paths::slash_string(h)),
                    None => self.dynamic(),
                }
                rest = &rest[1..];
            } else {
                // `~user`, `~+`, `~-`: not followed.
                self.dynamic();
                rest = &rest[end..];
            }
        }
        let mut chars = rest.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => match chars.next() {
                    Some('\n') | None => {}
                    Some(next) => self.literal(&next.to_string()),
                },
                // `[` may close in a later piece of the word (`.[e]nv` is split); an
                // unclosed class makes the word unknown in `finish`.
                '*' | '?' | '[' => self.glob_char(ch),
                // Closes a class opened in an earlier piece; harmless when there is none.
                ']' => {
                    self.lit.push(ch);
                    self.pattern.push(ch);
                }
                _ => self.literal(&ch.to_string()),
            }
        }
    }

    fn glob_char(&mut self, ch: char) {
        self.glob = true;
        self.lit.push(ch);
        self.pattern.push(ch);
    }

    fn finish(self, source: &str) -> Word {
        let brace = has_brace_expansion(&self.unquoted);
        if self.dynamic || brace || (self.glob && crate::paths::shell_glob(&self.pattern).is_none())
        {
            Word::Dyn(source.to_owned())
        } else if self.glob {
            Word::Glob {
                pattern: self.pattern,
                text: self.lit,
            }
        } else {
            Word::Lit(self.lit)
        }
    }
}

/// `{a,b}` or `{1..3}` in unquoted text.
fn has_brace_expansion(s: &str) -> bool {
    let mut rest = s;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            return false;
        };
        let inner = &after[..close];
        if inner.contains(',') || inner.contains("..") {
            return true;
        }
        rest = after;
    }
    false
}

/// Updates the possible working directories after `cd`/`pushd`/`popd`.
fn follow_cd(raw: &RawCommand, cwd: &mut CwdSet, env: &ShellEnv) {
    follow_cd_words(&raw.words, cwd, env);
}

fn follow_cd_words(words: &[Word], cwd: &mut CwdSet, env: &ShellEnv) {
    let Some(Word::Lit(name)) = words.first() else {
        return;
    };
    match name.as_str() {
        "cd" | "pushd" => {}
        "popd" => {
            cwd.unknown = true;
            return;
        }
        // `command cd x`, `builtin cd x` change the directory too.
        "command" | "builtin" => {
            let rest = words[1..]
                .iter()
                .position(|w| !w.lit().is_some_and(|s| s.starts_with('-')))
                .map_or(&[][..], |i| &words[1 + i..]);
            follow_cd_words(rest, cwd, env);
            return;
        }
        // `eval 'cd x'` runs in this shell; where it ends up is not followed.
        "eval" => {
            if words[1..].iter().any(|w| {
                w.display()
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .any(|t| matches!(t, "cd" | "pushd" | "popd"))
            }) {
                cwd.unknown = true;
            }
            return;
        }
        _ => return,
    }
    let target = words[1..]
        .iter()
        .find(|w| !w.lit().is_some_and(|s| s.starts_with('-') && s.len() > 1));
    let new_dirs: Option<Vec<PathBuf>> = match target {
        None => env.home.clone().map(|h| vec![crate::paths::normalize(&h)]),
        Some(Word::Lit(t)) if t == "-" => None,
        // `pushd +1` rotates the directory stack.
        Some(Word::Lit(t)) if name == "pushd" && t.starts_with('+') => None,
        Some(Word::Lit(t)) => Some(
            cwd.dirs
                .iter()
                .map(|d| crate::paths::normalize(&d.join(t)))
                .collect(),
        ),
        Some(_) => None,
    };
    // `cd` may fail, so the old directories stay possible.
    match new_dirs {
        Some(dirs) => {
            for d in dirs {
                cwd.add(d);
            }
        }
        None => cwd.unknown = true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn env() -> ShellEnv {
        ShellEnv {
            home: Some(PathBuf::from("/home/u")),
        }
    }

    fn names(cmd: &str) -> Vec<String> {
        let p = parse(cmd, &CwdSet::single(Path::new("/p")), &env());
        assert_eq!(p.error, None, "{cmd}");
        p.commands
            .iter()
            .map(|c| {
                c.words
                    .iter()
                    .map(|w| match w {
                        Word::Lit(s) => s.clone(),
                        Word::Glob { pattern, .. } => format!("G<{pattern}>"),
                        Word::Dyn(s) => format!("D<{s}>"),
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    #[test]
    fn splits_every_kind_of_list() {
        let cases: &[(&str, &[&str])] = &[
            ("a && b | c ; d", &["a", "b", "c", "d"]),
            ("a || b & c", &["a", "b", "c"]),
            ("(a; b) | c", &["a", "b", "c"]),
            ("{ a; b; }", &["a", "b"]),
            ("echo $(rm x)", &["rm x", "echo D<$(rm x)>"]),
            ("echo `rm x`", &["rm x", "echo D<`rm x`>"]),
            ("diff <(ls a) b", &["ls a", "diff D<<(ls a)> b"]),
            ("if a; then b; else c; fi", &["a", "b", "c"]),
            ("for i in $(x); do y; done", &["x", "y"]),
            ("while a; do b; done", &["a", "b"]),
            ("case $x in a) b;; esac", &["b"]),
            ("! rm a", &["rm a"]),
            ("a |& b", &["a", "b"]),
            ("echo \"a$(b)c\"", &["b", "echo D<\"a$(b)c\">"]),
            ("x=$(rm y)", &["rm y", ""]),
            ("export A=$(rm y)", &["rm y", "export D<A=$(rm y)>"]),
            ("f() { rm -rf /; }; f", &["", "rm -rf /", "f"]),
            ("ls # rm -rf /", &["ls"]),
        ];
        for (cmd, want) in cases {
            assert_eq!(names(cmd), *want, "{cmd}");
        }
    }

    #[test]
    fn removes_quotes_and_escapes() {
        let cases: &[(&str, &str)] = &[
            ("r\"\"m -rf", "rm -rf"),
            ("\\rm x", "rm x"),
            ("'rm' x", "rm x"),
            ("\"rm\" x", "rm x"),
            ("r\\m x", "rm x"),
            ("echo \"a\\\"b\"", "echo a\"b"),
            ("echo 'a\\b'", "echo a\\b"),
            ("cat ~/.ssh/id_rsa", "cat /home/u/.ssh/id_rsa"),
            (
                "cat $HOME/x ${HOME}/y \"$HOME/z\"",
                "cat /home/u/x /home/u/y /home/u/z",
            ),
            ("cat ~root/x", "cat D<~root/x>"),
            ("cat $X", "cat D<$X>"),
            ("cat *.rs", "cat G<*.rs>"),
            ("cat '*'.rs", "cat *.rs"),
            ("cat {a,b}", "cat D<{a,b}>"),
            ("cat .[e]nv", "cat G<.[e]nv>"),
            ("cat a[", "cat D<a[>"),
            ("$'\\x72m' x", "D<$'\\x72m'> x"),
            ("$X a", "D<$X> a"),
            ("git push > o --force", "git push --force"),
            ("> /dev/null rm -rf /", "rm -rf /"),
            ("echo $PWD", "echo /p"),
        ];
        for (cmd, want) in cases {
            assert_eq!(names(cmd), vec![(*want).to_owned()], "{cmd}");
        }
    }

    #[test]
    fn records_redirects_and_assignments() {
        let p = parse(
            "FOO=1 BAR=2 cat < in > out 2>&1 >> app &> /dev/null",
            &CwdSet::single(Path::new("/p")),
            &env(),
        );
        let c = &p.commands[0];
        assert_eq!(
            c.assignments
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            ["FOO", "BAR"]
        );
        let r: Vec<(&str, bool)> = c
            .redirects
            .iter()
            .map(|r| (r.target.display(), r.write))
            .collect();
        assert_eq!(
            r,
            [
                ("in", false),
                ("out", true),
                ("app", true),
                ("/dev/null", true)
            ]
        );
    }

    #[test]
    fn follows_cd() {
        let p = parse(
            "cd sub && ls; cd /etc; cat x",
            &CwdSet::single(Path::new("/p")),
            &env(),
        );
        let dirs: Vec<Vec<PathBuf>> = p.commands.iter().map(|c| c.cwd.dirs.clone()).collect();
        assert_eq!(dirs[1], [PathBuf::from("/p"), PathBuf::from("/p/sub")]);
        assert!(dirs[3].contains(&PathBuf::from("/etc")));
        let p = parse("cd \"$X\"; ls", &CwdSet::single(Path::new("/p")), &env());
        assert!(p.commands[1].cwd.unknown);
        let p = parse("(cd /etc); ls", &CwdSet::single(Path::new("/p")), &env());
        assert_eq!(p.commands[1].cwd.dirs, [PathBuf::from("/p")]);
    }

    #[test]
    fn reports_syntax_errors() {
        for cmd in [
            "echo \"unterminated",
            "a && ",
            "( a",
            "if a; then b",
            "cat <<EOF > x",
        ] {
            let p = parse(cmd, &CwdSet::single(Path::new("/p")), &env());
            assert!(p.error.is_some(), "{cmd}");
        }
        let long = "a".repeat(MAX_COMMAND_BYTES + 1);
        assert!(
            parse(&long, &CwdSet::single(Path::new("/p")), &env())
                .error
                .is_some()
        );
    }
}
