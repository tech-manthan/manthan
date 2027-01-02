//! Path handling shared by the file tools: resolve what the model wrote against the session's
//! directory, normalise it lexically, and show it back relative to the project root.

use std::path::{Component, Path, PathBuf};

use crate::ToolContext;

/// Resolves `input` (absolute, relative to `ctx.cwd`, or `~/…`) to an absolute, lexically
/// normalised path: `.` dropped, `..` applied, symlinks not resolved (as `PermissionTarget`
/// wants).
pub fn resolve(input: &str, ctx: &ToolContext) -> PathBuf {
    let trimmed = input.trim();
    let raw = if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| if trimmed == "~" { Some("") } else { None })
    {
        match home_dir() {
            Some(home) => home.join(rest),
            None => PathBuf::from(trimmed),
        }
    } else {
        PathBuf::from(trimmed)
    };
    let joined = if raw.is_absolute() {
        raw
    } else {
        ctx.cwd.join(raw)
    };
    normalize(&joined)
}

/// Lexical normalisation: removes `.` and applies `..` (never above the root).
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // Pop a normal component; at the root `..` stays the root.
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Where `path` (absolute, normalised) really is: every symlink on the way resolved, a
/// dangling final symlink followed to where it points, and missing components kept as they
/// are. A result inside the real project root is rebased onto [`ToolContext::project_root`]
/// as configured, so a root that itself contains a symlink (`/tmp` on macOS) does not make
/// every path look different.
pub fn real(path: &Path, ctx: &ToolContext) -> PathBuf {
    let resolved = resolve_links(path, 0);
    match std::fs::canonicalize(&ctx.project_root) {
        Ok(root) if root != ctx.project_root => match resolved.strip_prefix(&root) {
            Ok(rel) if rel.as_os_str().is_empty() => ctx.project_root.clone(),
            Ok(rel) => ctx.project_root.join(rel),
            Err(_) => resolved,
        },
        _ => resolved,
    }
}

/// Symlinks followed at most this deep (as the kernel's `ELOOP` limit).
const MAX_LINK_DEPTH: usize = 40;

fn resolve_links(path: &Path, depth: usize) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(path) {
        return c;
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return path.to_path_buf();
    };
    let parent = resolve_links(parent, depth);
    let joined = parent.join(name);
    if depth < MAX_LINK_DEPTH
        && let Ok(target) = std::fs::read_link(&joined)
    {
        // A dangling symlink: what a write would create is its target.
        return resolve_links(&normalize(&parent.join(target)), depth + 1);
    }
    joined
}

/// The permission target paths of `path`: the path as given and, when it differs, where it
/// really is ([`real`]), so a symlink never makes an outside file look like a project file.
pub fn targets(path: &Path, ctx: &ToolContext) -> Vec<PathBuf> {
    let real = real(path, ctx);
    if real == path {
        vec![path.to_path_buf()]
    } else {
        vec![path.to_path_buf(), real]
    }
}

/// `path` spelled with [`ToolContext::project_root`] when it is inside the project but written
/// another way: on Windows a resolved root carries the `\\?\` prefix, which paths from
/// elsewhere (a language server's `file://` URIs) never have. Other paths stay as they are.
pub fn rebase(path: &Path, ctx: &ToolContext) -> PathBuf {
    if path.starts_with(&ctx.project_root) {
        return path.to_path_buf();
    }
    let plain_root = ctx
        .project_root
        .to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'));
    match plain_root.and_then(|root| path.strip_prefix(root).ok()) {
        Some(rel) => ctx.project_root.join(rel),
        None => path.to_path_buf(),
    }
}

/// How a path is shown to the model: relative to the project root when inside it, else
/// absolute. Always with `/` separators.
pub fn display(path: &Path, ctx: &ToolContext) -> String {
    let shown = match path.strip_prefix(&ctx.project_root) {
        Ok(rel) if rel.as_os_str().is_empty() => PathBuf::from("."),
        Ok(rel) => rel.to_path_buf(),
        Err(_) => path.to_path_buf(),
    };
    shown.to_string_lossy().replace('\\', "/")
}

/// A directory for a sentence: like [`display`], but the root reads "the project root".
pub fn display_dir(path: &Path, ctx: &ToolContext) -> String {
    if path == ctx.project_root {
        "the project root".to_owned()
    } else {
        display(path, ctx)
    }
}

/// The user's home directory from the environment (`HOME`, else `USERPROFILE`).
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::context;

    #[test]
    fn resolves_and_normalises() {
        let root = std::env::temp_dir().join("proj");
        let ctx = context(root.clone());
        let cases = [
            ("src/main.rs", root.join("src/main.rs")),
            ("./src/../Cargo.toml", root.join("Cargo.toml")),
            ("a/./b/../c", root.join("a/c")),
            (" spaced.txt ", root.join("spaced.txt")),
        ];
        for (input, want) in cases {
            assert_eq!(resolve(input, &ctx), want, "input {input:?}");
        }
        let abs = root.join("x/../y");
        assert_eq!(resolve(abs.to_str().unwrap(), &ctx), root.join("y"));
    }

    #[test]
    fn parent_of_root_stays_root() {
        let p = normalize(Path::new("/../../a"));
        assert_eq!(p, PathBuf::from("/a"));
    }

    #[test]
    fn displays_relative_inside_root_and_absolute_outside() {
        let root = std::env::temp_dir().join("proj");
        let ctx = context(root.clone());
        assert_eq!(display(&root.join("src/lib.rs"), &ctx), "src/lib.rs");
        assert_eq!(display(&root, &ctx), ".");
        let outside = std::env::temp_dir().join("other/file");
        assert_eq!(
            display(&outside, &ctx),
            outside.to_string_lossy().replace('\\', "/")
        );
    }
}
