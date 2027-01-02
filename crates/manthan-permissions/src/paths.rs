//! Path helpers: lexical normalisation, symlink-aware forms, and path rule patterns.

use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

/// Removes `.` and `..` lexically (`..` at the root stays at the root).
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push(c);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The path with `/` separators, for glob matching.
pub(crate) fn slash_string(path: &Path) -> String {
    let s = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '\\' {
        s.replace('\\', "/")
    } else {
        s.into_owned()
    }
}

/// Escapes glob metacharacters with backslashes.
pub(crate) fn escape_glob(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '*' | '?' | '[' | ']' | '{' | '}' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Does the pattern contain an unescaped metacharacter?
pub(crate) fn has_glob_meta(s: &str) -> bool {
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            }
            '*' | '?' | '[' | '{' => return true,
            _ => {}
        }
    }
    false
}

fn unescape_glob(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Resolves `p` (as written in a shell word or a tool input) against `base`. `~` and `~/x`
/// expand to `home`. Returns a normalised absolute path.
pub(crate) fn resolve(base: &Path, p: &str, home: Option<&Path>) -> Option<PathBuf> {
    let joined = if p == "~" {
        home?.to_path_buf()
    } else if let Some(rest) = p.strip_prefix("~/") {
        home?.join(rest)
    } else {
        base.join(p)
    };
    Some(normalize(&joined))
}

/// The forms a path is checked in: as written (normalised) and, when `follow` is set, with
/// symlinks resolved (for the longest existing prefix). Deny rules match if any form matches;
/// allow rules and "inside the project" need every form.
pub(crate) fn forms(path: &Path, follow: bool) -> Vec<PathBuf> {
    let lexical = normalize(path);
    let mut out = vec![lexical.clone()];
    if follow
        && let Some(real) = canonical(&lexical)
        && real != lexical
    {
        out.push(real);
    }
    out
}

fn canonical(path: &Path) -> Option<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(&existing) {
            let mut out = without_verbatim_prefix(real);
            for part in rest.iter().rev() {
                out.push(part);
            }
            return Some(normalize(&out));
        }
        let name = existing.file_name()?.to_os_string();
        rest.push(name);
        if !existing.pop() {
            return None;
        }
    }
}

/// `path` without the `\\?\` prefix Windows gives canonical paths: roots and rules are
/// written without it, and its `/` form (`//?/C:/x`) reads back as another path. Other paths
/// are returned as they are.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    let Some(s) = path.to_str() else {
        return path;
    };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

/// Is `path` equal to or below `dir`?
pub(crate) fn is_within(path: &Path, dir: &Path) -> bool {
    path.starts_with(dir)
}

/// A compiled path rule (`Edit(src/**)`, `Read(./.env)`, `Read(~/.ssh)`, `Read(//etc/**)`).
#[derive(Debug, Clone)]
pub(crate) struct PathPattern {
    exact: GlobSet,
    folded: GlobSet,
    /// The exact paths named, if the pattern has no glob characters and is anchored (as
    /// written, under every form of the project root; symlinks are not followed).
    pub literal: Vec<PathBuf>,
    /// The glob patterns (absolute, before the `/**` variant), for overlap checks.
    patterns: Vec<String>,
}

impl PathPattern {
    /// Compiles `spec`; `roots` are the project root's forms (relative patterns are anchored
    /// there), `home` expands `~/`.
    pub(crate) fn compile(
        spec: &str,
        roots: &[PathBuf],
        home: Option<&Path>,
        follow: bool,
    ) -> Result<Self, String> {
        let spec = spec.trim();
        if spec.is_empty() {
            return Err("empty path pattern".to_owned());
        }
        let mut bases: Vec<String> = Vec::new();
        let mut anchored = true;
        if let Some(abs) = spec.strip_prefix("//") {
            bases.push(format!("/{}", abs.trim_end_matches('/')));
        } else if spec == "~" || spec.starts_with("~/") {
            let Some(home) = home else {
                return Ok(Self::nothing());
            };
            let rest = spec.trim_start_matches('~').trim_start_matches('/');
            let h = escape_glob(&slash_string(home));
            bases.push(join_pattern(&h, rest.trim_end_matches('/')));
        } else {
            let mut rel = spec;
            let explicit = rel.starts_with("./") || rel.starts_with('/');
            rel = rel.trim_start_matches("./").trim_start_matches('/');
            let rel = rel.trim_end_matches('/');
            anchored = explicit || rel.contains('/');
            let rel = if rel.is_empty() || rel == "." {
                String::new()
            } else if anchored {
                rel.to_owned()
            } else {
                format!("**/{rel}")
            };
            for root in roots {
                let r = escape_glob(&slash_string(root));
                bases.push(join_pattern(&r, &rel));
            }
        }
        // `dir/**` also covers `dir` itself (listing or searching it reads what is inside).
        let mut extra = Vec::new();
        for b in &bases {
            if let Some(dir) = b.strip_suffix("/**") {
                extra.push(dir.to_owned());
            }
        }
        bases.extend(extra);
        // The paths named exactly, before symlinks are resolved: naming a link does not name
        // what it points to (only these override a built-in deny).
        let literal: Vec<PathBuf> = if anchored && !has_glob_meta(spec) {
            bases
                .iter()
                .map(|b| PathBuf::from(unescape_glob(b)))
                .collect()
        } else {
            Vec::new()
        };
        // The literal start of each pattern with symlinks resolved (`/var` is `/private/var`
        // on macOS), so allow rules match the resolved form of a path too.
        if follow {
            let mut extra = Vec::new();
            for b in &bases {
                let (dir, rest) = split_glob(b);
                let (dir, rest) = if has_glob_meta(b) {
                    (dir, rest)
                } else {
                    (unescape_glob(b), String::new())
                };
                if dir.is_empty() {
                    continue;
                }
                for f in forms(Path::new(&dir), true).into_iter().skip(1) {
                    let e = escape_glob(&slash_string(&f));
                    let v = join_pattern(&e, &rest);
                    if !bases.contains(&v) && !extra.contains(&v) {
                        extra.push(v);
                    }
                }
            }
            bases.extend(extra);
        }
        let mut exact = GlobSetBuilder::new();
        let mut folded = GlobSetBuilder::new();
        for b in &bases {
            for p in [b.clone(), join_pattern(b, "**")] {
                for (set, ci) in [(&mut exact, false), (&mut folded, true)] {
                    let g = GlobBuilder::new(&p)
                        .literal_separator(true)
                        .backslash_escape(true)
                        .case_insensitive(ci)
                        .build()
                        .map_err(|e| e.kind().to_string())?;
                    set.add(g);
                }
            }
        }
        Ok(Self {
            exact: exact.build().map_err(|e| e.to_string())?,
            folded: folded.build().map_err(|e| e.to_string())?,
            literal,
            patterns: bases,
        })
    }

    fn nothing() -> Self {
        Self {
            exact: GlobSet::empty(),
            folded: GlobSet::empty(),
            literal: Vec::new(),
            patterns: Vec::new(),
        }
    }

    /// Case-sensitive match (allow rules).
    pub(crate) fn matches(&self, path: &Path) -> bool {
        self.exact.is_match(slash_string(path))
    }

    /// Case-insensitive match (deny and ask rules: macOS and Windows file systems fold case,
    /// so `.ENV` is `.env`).
    pub(crate) fn matches_folded(&self, path: &Path) -> bool {
        self.folded.is_match(slash_string(path))
    }

    /// Could a shell glob (absolute pattern) match a path this rule matches? Compared
    /// component by component, ignoring case; `**` spans any number of components.
    pub(crate) fn may_overlap(&self, shell_glob: &str) -> bool {
        let g = components(shell_glob);
        if g.len() > MAX_GLOB_COMPONENTS {
            // Not worth comparing; assume the worst.
            return true;
        }
        self.patterns.iter().any(|p| {
            let mut r = components(p);
            let base = overlaps(&r, &g);
            r.push(Comp::Any);
            base || overlaps(&r, &g)
        })
    }

    /// Does this exact (glob-free) rule name `path`?
    pub(crate) fn names_exactly(&self, path: &Path) -> bool {
        self.literal.iter().any(|l| normalize(l) == path)
    }
}

fn join_pattern(base: &str, rest: &str) -> String {
    if rest.is_empty() {
        base.to_owned()
    } else if base.ends_with('/') {
        format!("{base}{rest}")
    } else {
        format!("{base}/{rest}")
    }
}

#[derive(Debug, Clone)]
enum Comp {
    /// `**`.
    Any,
    /// One component: lower-cased glob text.
    One(String),
}

fn components(pattern: &str) -> Vec<Comp> {
    pattern
        .split('/')
        .filter(|c| !c.is_empty())
        .map(|c| {
            if c == "**" {
                Comp::Any
            } else {
                Comp::One(c.to_lowercase())
            }
        })
        .collect()
}

/// A plain name a one-component glob matches: wildcards replaced by nothing or `x`.
fn sample(c: &str) -> String {
    let mut out = String::new();
    let mut chars = c.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '*' => {}
            '?' => out.push('x'),
            '[' => {
                let mut first = None;
                for n in chars.by_ref() {
                    if n == ']' {
                        break;
                    }
                    if first.is_none() && n != '!' && n != '^' {
                        first = Some(n);
                    }
                }
                out.push(first.unwrap_or('x'));
            }
            _ => out.push(ch),
        }
    }
    out
}

fn one_matches(pattern: &str, name: &str) -> bool {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .is_ok_and(|g| g.compile_matcher().is_match(name))
}

fn comp_overlap(a: &str, b: &str) -> bool {
    a == b || one_matches(a, &sample(b)) || one_matches(b, &sample(a))
}

/// Longest shell glob (in components) [`PathPattern::may_overlap`] compares.
const MAX_GLOB_COMPONENTS: usize = 256;

/// Can some path match both component lists? `**` spans any number of components.
/// Dynamic programming over suffixes (no recursion, no exponential blow-up).
fn overlaps(a: &[Comp], b: &[Comp]) -> bool {
    let (la, lb) = (a.len(), b.len());
    let width = lb + 1;
    // dp[i * width + j]: a[i..] and b[j..] can overlap.
    let mut dp = vec![false; (la + 1) * width];
    let mut cache: std::collections::HashMap<(&str, &str), bool> = std::collections::HashMap::new();
    for i in (0..=la).rev() {
        for j in (0..=lb).rev() {
            let at = |i: usize, j: usize| dp[i * width + j];
            let v = match (a.get(i), b.get(j)) {
                (None, None) => true,
                (Some(Comp::Any), _) => at(i + 1, j) || (j < lb && at(i, j + 1)),
                (_, Some(Comp::Any)) => at(i, j + 1) || (i < la && at(i + 1, j)),
                (Some(Comp::One(x)), Some(Comp::One(y))) => {
                    at(i + 1, j + 1)
                        && *cache
                            .entry((x.as_str(), y.as_str()))
                            .or_insert_with(|| comp_overlap(x, y))
                }
                _ => false,
            };
            dp[i * width + j] = v;
        }
    }
    dp[0]
}

/// Most directory entries [`expand_glob`] looks at before giving up.
const MAX_GLOB_ENTRIES: usize = 10_000;

/// Expands an absolute shell glob on disk, as bash would (case folded, dot files included,
/// `**` as `*`). `None` when a directory cannot be read or too many entries are involved.
/// `budget` is the number of directory entries still allowed for the whole check; it is
/// shared by every glob of one command so a line of many globs cannot stall the check.
pub(crate) fn expand_glob(pattern: &str, budget: &std::cell::Cell<usize>) -> Option<Vec<PathBuf>> {
    let mut comps = pattern.split('/').filter(|c| !c.is_empty()).peekable();
    // Too deep to be worth a walk (as for the rule comparison): the pattern is compared with
    // the rules instead, which assumes the worst.
    if comps.clone().count() > MAX_GLOB_COMPONENTS {
        return None;
    }
    let mut current = vec![PathBuf::from("/")];
    // On Windows the first component is the drive (`C:`), a root of its own: `/` joined with
    // `C:` and then `Users` would be `C:Users`, a path relative to that drive's directory.
    if cfg!(windows)
        && let Some(drive) = comps.peek()
        && drive.len() == 2
        && drive.ends_with(':')
        && drive.as_bytes()[0].is_ascii_alphabetic()
    {
        current = vec![PathBuf::from(format!("{drive}\\"))];
        comps.next();
    }
    let mut seen = 0usize;
    for comp in comps {
        let mut next = Vec::new();
        if has_glob_meta(comp) {
            let comp = if comp == "**" { "*" } else { comp };
            let glob = GlobBuilder::new(comp)
                .literal_separator(true)
                .backslash_escape(true)
                .case_insensitive(true)
                .build()
                .ok()?
                .compile_matcher();
            for dir in &current {
                let entries = match std::fs::read_dir(dir) {
                    Ok(e) => e,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => continue,
                    Err(_) => return None,
                };
                for entry in entries {
                    seen += 1;
                    if seen > MAX_GLOB_ENTRIES || budget.get() == 0 {
                        return None;
                    }
                    budget.set(budget.get() - 1);
                    let name = entry.ok()?.file_name();
                    if glob.is_match(&name) {
                        next.push(dir.join(name));
                    }
                }
            }
        } else {
            let name = unescape_glob(comp);
            next = current
                .iter()
                .map(|d| d.join(&name))
                .filter(|p| p.symlink_metadata().is_ok())
                .collect();
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }
    Some(current)
}

/// Compiles a shell glob word (already made absolute) for matching against examples.
pub(crate) fn shell_glob(pattern: &str) -> Option<globset::GlobMatcher> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .backslash_escape(true)
        .case_insensitive(true)
        .build()
        .ok()
        .map(|g| g.compile_matcher())
}

/// Splits a shell glob into its literal directory (unescaped) and the pattern after it
/// (`src/*/x` -> (`src`, `*/x`), `.e*` -> (``, `.e*`), `/*` -> (`/`, `*`)).
pub(crate) fn split_glob(pattern: &str) -> (String, String) {
    let mut cut = pattern.len();
    let mut chars = pattern.char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            }
            '*' | '?' | '[' | '{' => {
                cut = i;
                break;
            }
            _ => {}
        }
    }
    let head = &pattern[..cut];
    match head.rfind('/') {
        Some(0) => ("/".to_owned(), pattern[1..].to_owned()),
        Some(i) => (unescape_glob(&head[..i]), pattern[i + 1..].to_owned()),
        None => (String::new(), pattern.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes() {
        for (input, want) in [
            ("/a/b/../c", "/a/c"),
            ("/a/./b//c/", "/a/b/c"),
            ("/../../x", "/x"),
            ("/a/b/../../..", "/"),
        ] {
            assert_eq!(normalize(Path::new(input)), PathBuf::from(want), "{input}");
        }
    }

    #[test]
    fn compiles_rule_paths() {
        let roots = [PathBuf::from("/p")];
        let home = Path::new("/h");
        let cases: &[(&str, &str, bool)] = &[
            ("src/**", "/p/src/a/b.rs", true),
            ("src/**", "/p/other/src/a.rs", false),
            ("src", "/p/src/a.rs", true),
            ("./.env", "/p/.env", true),
            ("./.env", "/p/sub/.env", false),
            (".env", "/p/sub/.env", true),
            ("*.pem", "/p/a/b/c.pem", true),
            ("*.pem", "/q/c.pem", false),
            ("~/.ssh", "/h/.ssh/id_rsa", true),
            ("~/.ssh/**", "/h/.ssh/id_rsa", true),
            ("//etc/**", "/etc/passwd", true),
            ("/src/*.rs", "/p/src/a.rs", true),
            ("/src/*.rs", "/p/src/a/b.rs", false),
            ("**", "/p/x", true),
            ("**", "/q/x", false),
        ];
        for (spec, path, want) in cases {
            let p = PathPattern::compile(spec, &roots, Some(home), false).unwrap();
            assert_eq!(p.matches(Path::new(path)), *want, "{spec} vs {path}");
        }
        let p = PathPattern::compile("./.env", &roots, Some(home), false).unwrap();
        assert!(p.matches_folded(Path::new("/p/.ENV")));
        assert!(!p.matches(Path::new("/p/.ENV")));
        assert!(p.names_exactly(Path::new("/p/.env")));
        let p = PathPattern::compile(".env", &roots, Some(home), false).unwrap();
        assert!(!p.names_exactly(Path::new("/p/.env")));
    }

    #[test]
    fn glob_helpers() {
        assert_eq!(
            split_glob("/p/src/*.rs"),
            ("/p/src".to_owned(), "*.rs".to_owned())
        );
        assert_eq!(split_glob(".e*"), (String::new(), ".e*".to_owned()));
        assert_eq!(split_glob("/*"), ("/".to_owned(), "*".to_owned()));
        let roots = [PathBuf::from("/p")];
        let env = PathPattern::compile("//**/.env*", &roots, None, false).unwrap();
        assert!(env.may_overlap("/p/.e*"));
        assert!(env.may_overlap("/p/*/.E*"));
        assert!(!env.may_overlap("/p/src/*.rs"));
        let ssh = PathPattern::compile("~/.ssh", &roots, Some(Path::new("/h")), false).unwrap();
        assert!(ssh.may_overlap("/h/.ss*/id_rsa"));
        assert!(ssh.may_overlap("/h/*/id_*"));
        assert!(ssh.may_overlap("/h/.ssh/*"));
        assert!(!ssh.may_overlap("/h/src/*.rs"));
    }
}
