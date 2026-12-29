//! [`MemoryLoader`] on the file system: `AGENTS.md` and `MANTHAN.md` files and their `@path`
//! imports.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;

use crate::StoreError;
use crate::memory::{MemoryFile, MemoryLoader, MemoryScope};
use crate::paths::ManthanHome;

/// Default most bytes of one memory file with its imports expanded.
pub const DEFAULT_MAX_MEMORY_BYTES: usize = 128 * 1024;

/// Memory file names read at every level, in this order.
const NAMES: [&str; 2] = ["AGENTS.md", "MANTHAN.md"];
/// Read at the project root as well, for compatibility.
const CLAUDE: &str = "CLAUDE.md";

/// Loads memory files from disk.
///
/// `@path` imports (a word that starts with `@` at the start of a line or after a space or
/// bracket, outside code, and looks like a path: it contains `/` or `.` or starts with `~`) are
/// expanded after the line that names them, relative to the importing file; `~/` is the user's
/// home directory. Each import that is not expanded leaves a note in the text and a warning in
/// the log: not found, outside the allowed roots, a cycle, already loaded, deeper than
/// `max_import_depth`, over the size limit, or binary.
///
/// Allowed roots: project and directory memory (which come with a repository and are not
/// trusted) may import only inside the project root; user memory may also import from the
/// Manthan home and the user's home directory. `credentials.json` and `sessions.db` are never
/// imported, nor are `.env*` files and files under `.ssh`, `.gnupg`, `.aws`, `.git`, `.docker`
/// or `.kube`. Files are read at most up to the size limit. A project or directory `AGENTS.md`
/// that is a link to a file outside the project is not read.
#[derive(Debug, Clone)]
pub struct FsMemoryLoader {
    home: ManthanHome,
    max_depth: u32,
    max_bytes: usize,
    user_home: Option<PathBuf>,
}

impl FsMemoryLoader {
    /// A loader for `home`'s user memory, expanding imports at most `max_import_depth` deep.
    /// The user's home directory (`~/`) comes from `HOME` (or `USERPROFILE`).
    pub fn new(home: ManthanHome, max_import_depth: u32) -> Self {
        let user_home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        Self {
            home,
            max_depth: max_import_depth,
            max_bytes: DEFAULT_MAX_MEMORY_BYTES,
            user_home,
        }
    }

    /// Most bytes of one memory file with its imports (default [`DEFAULT_MAX_MEMORY_BYTES`]).
    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// The directory `~/` stands for (`None`: `~/` imports are refused).
    #[must_use]
    pub fn with_user_home(mut self, user_home: Option<PathBuf>) -> Self {
        self.user_home = user_home;
        self
    }

    fn load_sync(&self, project_root: &Path) -> Result<Vec<MemoryFile>, StoreError> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let project = canonical_dir(project_root);
        let user_roots = [
            canonical_dir(self.home.root()),
            project.clone(),
            self.user_home.as_deref().and_then(canonical_dir),
        ];
        for name in NAMES {
            let user_file = self.home.root().join(name);
            if let Some(file) =
                self.top_level(&user_file, MemoryScope::User, &user_roots, None, &mut seen)?
            {
                out.push(file);
            }
        }
        let Some(project) = project else {
            return Ok(out);
        };
        let roots = [Some(project.clone())];
        for name in [NAMES[0], NAMES[1], CLAUDE] {
            let path = project_root.join(name);
            if let Some(file) = self.top_level(
                &path,
                MemoryScope::Project,
                &roots,
                Some(&project),
                &mut seen,
            )? {
                out.push(file);
            }
        }
        Ok(out)
    }

    fn load_directory_sync(
        &self,
        project_root: &Path,
        dir: &Path,
        already: &[PathBuf],
    ) -> Result<Vec<MemoryFile>, StoreError> {
        let Some(root) = canonical_dir(project_root) else {
            return Ok(Vec::new());
        };
        let dir = if dir.is_absolute() {
            dir.to_owned()
        } else {
            project_root.join(dir)
        };
        let Some(mut target) = deepest_existing(&normalise(&dir)) else {
            return Ok(Vec::new());
        };
        if target.is_file()
            && let Some(parent) = target.parent()
        {
            target = parent.to_owned();
        }
        let Ok(relative) = target.strip_prefix(&root) else {
            return Ok(Vec::new());
        };
        let mut seen: HashSet<PathBuf> = already
            .iter()
            .flat_map(|p| [Some(p.clone()), std::fs::canonicalize(p).ok()])
            .flatten()
            .collect();
        let roots = [Some(root.clone())];
        let mut shown = project_root.to_owned();
        let mut out = Vec::new();
        for component in relative.components() {
            shown.push(component);
            for name in NAMES {
                let path = shown.join(name);
                if seen.contains(&path) {
                    continue;
                }
                if let Some(file) = self.top_level(
                    &path,
                    MemoryScope::Directory,
                    &roots,
                    Some(&root),
                    &mut seen,
                )? {
                    out.push(file);
                }
            }
        }
        Ok(out)
    }

    /// Reads one memory file and expands its imports. `None` when it does not exist or was
    /// loaded already. `confine`: the file itself must resolve inside this directory.
    fn top_level(
        &self,
        path: &Path,
        scope: MemoryScope,
        roots: &[Option<PathBuf>],
        confine: Option<&Path>,
        seen: &mut HashSet<PathBuf>,
    ) -> Result<Option<MemoryFile>, StoreError> {
        let canonical = match std::fs::canonicalize(path) {
            Ok(c) if c.is_file() => c,
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(StoreError::Io {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        if !seen.insert(canonical.clone()) {
            return Ok(None);
        }
        let file = |content| MemoryFile {
            scope,
            path: path.to_owned(),
            content,
        };
        if let Some(dir) = confine
            && !canonical.starts_with(dir)
        {
            tracing::warn!(path = %path.display(), target = %canonical.display(),
                "memory file links outside the project; not read");
            return Ok(Some(file(format!(
                "<!-- manthan: {} not read: it links to a file outside the project -->\n",
                path.display()
            ))));
        }
        let bytes = read_at_most(&canonical, self.max_bytes).map_err(|source| StoreError::Io {
            path: path.to_owned(),
            source,
        })?;
        if bytes.contains(&0) {
            tracing::warn!(path = %path.display(), "memory file is binary; not read");
            return Ok(Some(file(format!(
                "<!-- manthan: {} not read: binary file -->\n",
                path.display()
            ))));
        }
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        let mut budget = self.max_bytes;
        if text.len() > budget {
            let mut cut = budget;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
            let _ = write!(
                text,
                "\n<!-- manthan: {} cut at {} bytes (size limit) -->\n",
                path.display(),
                self.max_bytes
            );
            tracing::warn!(path = %path.display(), limit = self.max_bytes,
                "memory file over the size limit; cut");
        }
        budget = budget.saturating_sub(text.len());
        let roots: Vec<PathBuf> = roots.iter().flatten().cloned().collect();
        let mut expander = Expander {
            loader: self,
            roots: &roots,
            denied: self.denied(),
            seen,
            budget,
        };
        let mut stack = vec![canonical.clone()];
        let content = expander.expand(&text, &canonical, 0, &mut stack);
        Ok(Some(file(content)))
    }

    /// Files never imported, resolved.
    fn denied(&self) -> Vec<PathBuf> {
        let db = self.home.database_file();
        let mut files = vec![self.home.credentials_file(), db.clone()];
        for suffix in ["-wal", "-shm"] {
            let mut name = db.as_os_str().to_owned();
            name.push(suffix);
            files.push(PathBuf::from(name));
        }
        files
            .into_iter()
            .flat_map(|f| [std::fs::canonicalize(&f).ok(), Some(f)])
            .flatten()
            .collect()
    }
}

#[async_trait]
impl MemoryLoader for FsMemoryLoader {
    async fn load(&self, project_root: &Path) -> Result<Vec<MemoryFile>, StoreError> {
        let this = self.clone();
        let root = project_root.to_owned();
        tokio::task::spawn_blocking(move || this.load_sync(&root))
            .await
            .map_err(|e| StoreError::Import(format!("loader task failed: {e}")))?
    }

    async fn load_directory(
        &self,
        project_root: &Path,
        dir: &Path,
        already: &[PathBuf],
    ) -> Result<Vec<MemoryFile>, StoreError> {
        let this = self.clone();
        let (root, dir, already) = (project_root.to_owned(), dir.to_owned(), already.to_vec());
        tokio::task::spawn_blocking(move || this.load_directory_sync(&root, &dir, &already))
            .await
            .map_err(|e| StoreError::Import(format!("loader task failed: {e}")))?
    }
}

/// The first `limit + 1` bytes of a file at most (one more than allowed shows it is too big),
/// so a huge file in a repository is never read whole.
fn read_at_most(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Directories whose files are never imported (keys, cloud credentials, git config with
/// tokens), matched on any component below the allowed root.
const SENSITIVE_DIRS: &[&str] = &[".ssh", ".gnupg", ".aws", ".git", ".docker", ".kube"];

/// Whether a path (relative to the allowed root it is in) is a secret that memory must never
/// pull into the context: a `.env*` file or anything under [`SENSITIVE_DIRS`]. The permission
/// engine denies these to tools by default; memory loading does not go through it.
fn is_sensitive(relative: &Path) -> bool {
    let name = relative
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    name.starts_with(".env")
        || relative.components().any(|c| {
            let c = c.as_os_str().to_string_lossy().to_ascii_lowercase();
            SENSITIVE_DIRS.contains(&c.as_str())
        })
}

/// The resolved directory, or `None` when it does not exist.
fn canonical_dir(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok().filter(|p| p.is_dir())
}

/// Removes `.` and resolves `..` without touching the disk.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The resolved form of `path`, or of its deepest ancestor that exists.
fn deepest_existing(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|p| std::fs::canonicalize(p).ok())
}

/// Why an import was not expanded.
enum Skip {
    NotFound,
    NoHome,
    Outside,
    Denied,
    NotAFile,
    Cycle,
    AlreadyLoaded,
    TooDeep,
    TooBig,
    Binary,
    Unreadable(std::io::Error),
}

impl std::fmt::Display for Skip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("not found"),
            Self::NoHome => f.write_str("no home directory for `~/`"),
            Self::Outside => f.write_str("outside the allowed directories"),
            Self::Denied => f.write_str("this file is never imported"),
            Self::NotAFile => f.write_str("not a file"),
            Self::Cycle => f.write_str("import cycle"),
            Self::AlreadyLoaded => f.write_str("already loaded above"),
            Self::TooDeep => f.write_str("imports nested too deep"),
            Self::TooBig => f.write_str("size limit reached"),
            Self::Binary => f.write_str("binary file"),
            Self::Unreadable(e) => write!(f, "unreadable: {e}"),
        }
    }
}

struct Expander<'a> {
    loader: &'a FsMemoryLoader,
    roots: &'a [PathBuf],
    denied: Vec<PathBuf>,
    seen: &'a mut HashSet<PathBuf>,
    budget: usize,
}

impl Expander<'_> {
    /// `text` (of the file `file`, at import depth `depth`) with its imports expanded.
    fn expand(&mut self, text: &str, file: &Path, depth: u32, stack: &mut Vec<PathBuf>) -> String {
        let mut out = String::with_capacity(text.len());
        let mut fence: Option<&str> = None;
        for line in text.split_inclusive('\n') {
            out.push_str(line);
            let trimmed = line.trim_start();
            if let Some(open) = fence {
                if trimmed.starts_with(open) {
                    fence = None;
                }
                continue;
            }
            if let Some(marker) = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m)) {
                fence = Some(marker);
                continue;
            }
            for import in imports_in(line) {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                match self.import(&import, file, depth, stack) {
                    Ok(body) => {
                        let _ = writeln!(out, "<!-- @{import} (imported) -->");
                        out.push_str(&body);
                        if !body.ends_with('\n') {
                            out.push('\n');
                        }
                        let _ = writeln!(out, "<!-- end @{import} -->");
                    }
                    Err(skip) => {
                        tracing::warn!(file = %file.display(), import = %import, reason = %skip,
                            "memory import not expanded");
                        let _ = writeln!(out, "<!-- manthan: @{import} not imported: {skip} -->");
                    }
                }
            }
        }
        out
    }

    fn import(
        &mut self,
        import: &str,
        from: &Path,
        depth: u32,
        stack: &mut Vec<PathBuf>,
    ) -> Result<String, Skip> {
        let target = if let Some(rest) = import.strip_prefix("~/") {
            self.loader
                .user_home
                .as_ref()
                .ok_or(Skip::NoHome)?
                .join(rest)
        } else {
            from.parent().unwrap_or(Path::new("")).join(import)
        };
        let canonical = std::fs::canonicalize(&target).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Skip::NotFound,
            _ => Skip::Unreadable(e),
        })?;
        if self.denied.contains(&canonical) {
            return Err(Skip::Denied);
        }
        let Some(root) = self.roots.iter().find(|r| canonical.starts_with(r)) else {
            return Err(Skip::Outside);
        };
        if is_sensitive(canonical.strip_prefix(root).unwrap_or(&canonical)) {
            return Err(Skip::Denied);
        }
        if !canonical.is_file() {
            return Err(Skip::NotAFile);
        }
        if stack.contains(&canonical) {
            return Err(Skip::Cycle);
        }
        if self.seen.contains(&canonical) {
            return Err(Skip::AlreadyLoaded);
        }
        if depth >= self.loader.max_depth {
            return Err(Skip::TooDeep);
        }
        let bytes = read_at_most(&canonical, self.budget).map_err(Skip::Unreadable)?;
        if bytes.contains(&0) {
            return Err(Skip::Binary);
        }
        if bytes.len() > self.budget {
            return Err(Skip::TooBig);
        }
        self.budget -= bytes.len();
        self.seen.insert(canonical.clone());
        let text = String::from_utf8_lossy(&bytes).into_owned();
        stack.push(canonical.clone());
        let body = self.expand(&text, &canonical, depth + 1, stack);
        stack.pop();
        Ok(body)
    }
}

/// The `@path` imports of one line, outside inline code.
fn imports_in(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut in_code = false;
    let mut prev: Option<char> = None;
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '`' {
            in_code = !in_code;
        } else if c == '@'
            && !in_code
            && prev.is_none_or(|p| p.is_whitespace() || matches!(p, '(' | '['))
        {
            let rest = &line[i + 1..];
            let end = rest
                .find(|ch: char| ch.is_whitespace() || ch == '`')
                .unwrap_or(rest.len());
            let word = rest[..end]
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"']);
            if !word.is_empty()
                && (word.contains('/') || word.contains('.') || word.starts_with('~'))
            {
                found.push(word.to_owned());
            }
            while chars.peek().is_some_and(|(j, _)| *j < i + 1 + end) {
                chars.next();
            }
            prev = rest[..end].chars().last().or(Some(c));
            continue;
        }
        prev = Some(c);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_imports() {
        let cases: &[(&str, &[&str])] = &[
            ("@docs/style.md", &["docs/style.md"]),
            ("See @docs/a.md, and @b.md.", &["docs/a.md", "b.md"]),
            ("mail me@example.com", &[]),
            ("ping @alice about it", &[]),
            ("`@types/node` is a package", &[]),
            ("(@x/y.md) and [@~/notes.md]", &["x/y.md", "~/notes.md"]),
            ("@../shared/rules.md", &["../shared/rules.md"]),
            ("@", &[]),
            ("a `code` then @c.md", &["c.md"]),
        ];
        for (line, want) in cases {
            assert_eq!(imports_in(line), *want, "{line:?}");
        }
    }

    #[test]
    fn sensitive_paths() {
        for (path, want) in [
            (".env", true),
            ("config/.env.local", true),
            (".ENVRC", true),
            (".ssh/id_ed25519", true),
            ("a/.git/config", true),
            (".aws/credentials", true),
            ("docs/env.md", false),
            ("docs/.github/x.md", false),
            ("notes.md", false),
        ] {
            assert_eq!(is_sensitive(Path::new(path)), want, "{path}");
        }
    }

    #[test]
    fn reads_at_most_one_byte_over_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        std::fs::write(&path, vec![b'a'; 100]).unwrap();
        assert_eq!(read_at_most(&path, 10).unwrap().len(), 11);
        assert_eq!(read_at_most(&path, 100).unwrap().len(), 100);
        assert_eq!(read_at_most(&path, 0).unwrap().len(), 1);
    }

    #[test]
    fn normalises_lexically() {
        assert_eq!(
            normalise(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(normalise(Path::new("/a/../../b")), PathBuf::from("/b"));
    }
}
