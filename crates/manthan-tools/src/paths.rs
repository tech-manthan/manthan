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
