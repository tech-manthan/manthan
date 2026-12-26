//! The suggestions menu: matching (prefix first, then substring, then the letters in order),
//! the menu state, and the background index of project files for `@` mentions.

use std::path::Path;

/// Most entries a menu keeps after filtering.
pub const MAX_ITEMS: usize = 50;
/// Rows the menu shows at once (it scrolls with the selection).
pub const VISIBLE: usize = 8;
/// Directories never indexed, whatever the ignore files say.
pub const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules"];

/// One entry of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// What is inserted (and shown first).
    pub value: String,
    /// What it is or does, shown dimmed after the value.
    pub detail: String,
}

impl Suggestion {
    /// A suggestion.
    pub fn new(value: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            detail: detail.into(),
        }
    }
}

/// What the menu completes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuKind {
    /// A command name after `/`.
    Command,
    /// The argument of this command (`/model`, `/mode`, `/resume`).
    Argument(String),
    /// A file after `@`.
    File,
}

/// The open menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    /// What it completes.
    pub kind: MenuKind,
    /// The matches, best first.
    pub items: Vec<Suggestion>,
    /// The highlighted entry.
    pub selected: usize,
    /// Where the word being completed starts in the input, in characters.
    pub start: usize,
}

impl Menu {
    /// The highlighted entry.
    pub fn current(&self) -> Option<&Suggestion> {
        self.items.get(self.selected)
    }

    /// Moves the highlight, wrapping around.
    pub fn step(&mut self, down: bool) {
        let n = self.items.len();
        if n == 0 {
            return;
        }
        self.selected = if down {
            (self.selected + 1) % n
        } else {
            (self.selected + n - 1) % n
        };
    }

    /// The first row shown, so the selection is always visible.
    pub fn first_visible(&self) -> usize {
        (self.selected + 1).saturating_sub(VISIBLE)
    }
}

/// How well `query` matches `text` (lower is better), or `None`. Case-insensitive.
/// `(0, 0)`: `text` (or its last path part) is `query`; `(0, 1)`: starts with it; `1`:
/// contains it; `2`: has its letters in order.
pub fn score(query: &str, text: &str) -> Option<(u8, usize)> {
    if query.is_empty() {
        return Some((0, 0));
    }
    let q = query.to_lowercase();
    let t = text.to_lowercase();
    let base = t.rsplit('/').next().unwrap_or(&t);
    // What was typed in full comes first: `/mode` must not pick `/model`.
    if t == q || base == q {
        return Some((0, 0));
    }
    if t.starts_with(&q) || base.starts_with(&q) {
        return Some((0, 1));
    }
    if let Some(at) = t.find(&q) {
        return Some((1, at));
    }
    let mut letters = q.chars();
    let mut want = letters.next();
    let mut spread = 0usize;
    let mut started = false;
    for c in t.chars() {
        match want {
            Some(w) if w == c => {
                started = true;
                want = letters.next();
            }
            Some(_) if started => spread += 1,
            Some(_) => {}
            None => break,
        }
    }
    want.is_none().then_some((2, spread))
}

/// `items` matching `query`, best first (ties keep their order), at most [`MAX_ITEMS`].
/// Letters-in-order matches only when nothing matches better.
pub fn filter(query: &str, items: impl IntoIterator<Item = Suggestion>) -> Vec<Suggestion> {
    let mut scored: Vec<((u8, usize), usize, Suggestion)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(i, s)| score(query, &s.value).map(|sc| (sc, i, s)))
        .collect();
    // Letters-in-order matches are noise next to real prefix or substring matches.
    if scored.iter().any(|(sc, _, _)| sc.0 < 2) {
        scored.retain(|(sc, _, _)| sc.0 < 2);
    }
    scored.sort_by_key(|a| (a.0, a.1));
    scored
        .into_iter()
        .take(MAX_ITEMS)
        .map(|(_, _, s)| s)
        .collect()
}

/// The files under `root` (the working directory) relative to it, honouring `.gitignore` and `.ignore`, without
/// hidden files and [`SKIP_DIRS`], and (with `sensitive`) without files that look like
/// secrets. `chunk` is called with batches as they are found; at most `limit` files.
pub fn index_files(root: &Path, limit: usize, sensitive: bool, mut chunk: impl FnMut(Vec<String>)) {
    let filter = sensitive.then(manthan_tools::sensitive::Filter::new);
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .hidden(true)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .sort_by_file_name(std::cmp::Ord::cmp);
    builder.filter_entry(move |entry| {
        if entry.depth() == 0 {
            return true;
        }
        let name = entry.file_name().to_string_lossy();
        let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
        if is_dir && SKIP_DIRS.contains(&name.as_ref()) {
            return false;
        }
        filter.as_ref().is_none_or(|f| !f.skip(entry.path()))
    });
    let mut batch = Vec::new();
    let mut count = 0usize;
    for entry in builder.build().flatten() {
        if count >= limit {
            break;
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        batch.push(relative(rel));
        count += 1;
        if batch.len() >= 500 {
            chunk(std::mem::take(&mut batch));
        }
    }
    if !batch.is_empty() {
        chunk(batch);
    }
}

fn relative(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::assert_is_empty)]

    use super::*;

    fn values(items: &[Suggestion]) -> Vec<&str> {
        items.iter().map(|s| s.value.as_str()).collect()
    }

    #[test]
    fn prefix_beats_substring_beats_letters_in_order() {
        let items = [
            "/compact",
            "/context",
            "/clear",
            "/model",
            "/mode",
            "/permissions",
        ]
        .map(|v| Suggestion::new(v, ""));
        assert_eq!(
            values(&filter("/co", items.clone())),
            ["/compact", "/context"]
        );
        assert_eq!(values(&filter("/mo", items.clone())), ["/model", "/mode"]);
        assert_eq!(values(&filter("/pms", items.clone())), ["/permissions"]);
        assert_eq!(values(&filter("ode", items.clone())), ["/model", "/mode"]);
        assert!(filter("/zz", items.clone()).is_empty());
        assert_eq!(filter("", items).len(), 6);
    }

    #[test]
    fn file_names_match_on_their_last_part() {
        let items = [
            "src/lib.rs",
            "src/tui/app.rs",
            "docs/app-notes.md",
            "Cargo.toml",
        ]
        .map(|v| Suggestion::new(v, ""));
        assert_eq!(
            values(&filter("app", items.clone())),
            ["src/tui/app.rs", "docs/app-notes.md"]
        );
        assert_eq!(values(&filter("CARGO", items.clone())), ["Cargo.toml"]);
        assert_eq!(values(&filter("stapp", items)), ["src/tui/app.rs"]);
    }

    #[test]
    fn menu_steps_wrap() {
        let mut menu = Menu {
            kind: MenuKind::Command,
            items: vec![Suggestion::new("a", ""), Suggestion::new("b", "")],
            selected: 0,
            start: 0,
        };
        menu.step(false);
        assert_eq!(menu.selected, 1);
        menu.step(true);
        assert_eq!(menu.selected, 0);
    }

    #[test]
    fn the_index_skips_ignored_hidden_and_build_folders_and_stops_at_the_limit() {
        let dir = std::env::temp_dir().join(format!(
            "manthan-cli-index-{}-{}",
            std::process::id(),
            crate::files::now_ms()
        ));
        for f in [
            "src/main.rs",
            "README.md",
            "target/debug/out",
            "node_modules/x/index.js",
            "ignored/a.txt",
            ".hidden/b.txt",
            ".env",
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        std::fs::write(dir.join(".gitignore"), "ignored/\n").unwrap();
        let mut found = Vec::new();
        index_files(&dir, 100, true, |batch| found.extend(batch));
        found.sort();
        assert_eq!(found, ["README.md", "src/main.rs"]);
        let mut few = Vec::new();
        index_files(&dir, 1, true, |batch| few.extend(batch));
        assert_eq!(few.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
