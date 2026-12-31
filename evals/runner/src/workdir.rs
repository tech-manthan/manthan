//! Fresh temporary copies of sample repos, and laying reference solutions over them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::task::Solution;

/// Build output and caches never copied from a sample repo.
const SKIP: &[&str] = &["target", "node_modules", "__pycache__", ".pytest_cache"];

/// A directory under the system temp dir, removed on drop unless kept.
#[derive(Debug)]
pub struct TempDir {
    path: PathBuf,
    keep: bool,
}

impl TempDir {
    /// Creates `<tmp>/manthan-eval-<label>-<unique>` (canonical path, so `/tmp` symlinks on
    /// macOS do not make paths look outside the project).
    pub fn new(label: &str) -> std::io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let safe: String = label
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let path = std::env::temp_dir().join(format!(
            "manthan-eval-{safe}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path)?;
        Ok(Self {
            path: std::fs::canonicalize(path)?,
            keep: false,
        })
    }

    /// The directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Leaves the directory on disk when dropped.
    pub fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Copies the tree `from` into `to` (created if missing), skipping build output. Symlinks are
/// refused: sample repos hold plain files only.
pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    let mut entries: Vec<_> = std::fs::read_dir(from)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        if SKIP.iter().any(|s| name == *s) {
            continue;
        }
        let kind = entry.file_type()?;
        let src = entry.path();
        let dst = to.join(&name);
        if kind.is_symlink() {
            return Err(std::io::Error::other(format!(
                "{}: symlinks are not allowed in sample repos",
                src.display()
            )));
        } else if kind.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

/// Applies a reference solution to a repo copy and returns its final answer text.
pub fn apply_solution(solution: &Solution, work: &Path) -> std::io::Result<String> {
    if let Some(files) = &solution.files {
        copy_tree(files, work)?;
    }
    if let Some(list) = &solution.delete {
        for line in std::fs::read_to_string(list)?.lines() {
            let rel = line.trim();
            if rel.is_empty() || rel.starts_with('#') {
                continue;
            }
            if Path::new(rel).is_absolute() || rel.split('/').any(|p| p == "..") {
                return Err(std::io::Error::other(format!(
                    "delete.txt: {rel} must be a relative path inside the repo"
                )));
            }
            let path = work.join(rel);
            if path.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                std::fs::remove_file(path)?;
            }
        }
    }
    match &solution.answer {
        Some(path) => std::fs::read_to_string(path),
        None => Ok(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_skips_build_output_and_overlay_replaces_files() {
        let src = TempDir::new("src").unwrap();
        std::fs::create_dir_all(src.path().join("a/target")).unwrap();
        std::fs::write(src.path().join("a/x.txt"), "one").unwrap();
        std::fs::write(src.path().join("a/target/junk"), "junk").unwrap();
        std::fs::write(src.path().join("gone.txt"), "bye").unwrap();
        let dst = TempDir::new("dst").unwrap();
        copy_tree(src.path(), dst.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dst.path().join("a/x.txt")).unwrap(),
            "one"
        );
        assert!(!dst.path().join("a/target").exists());

        let sol = TempDir::new("sol").unwrap();
        std::fs::create_dir_all(sol.path().join("files/a")).unwrap();
        std::fs::write(sol.path().join("files/a/x.txt"), "two").unwrap();
        std::fs::write(sol.path().join("answer.md"), "because").unwrap();
        std::fs::write(sol.path().join("delete.txt"), "# comment\ngone.txt\n").unwrap();
        let solution = Solution {
            label: "solution".into(),
            files: Some(sol.path().join("files")),
            answer: Some(sol.path().join("answer.md")),
            delete: Some(sol.path().join("delete.txt")),
            run: None,
        };
        assert_eq!(apply_solution(&solution, dst.path()).unwrap(), "because");
        assert_eq!(
            std::fs::read_to_string(dst.path().join("a/x.txt")).unwrap(),
            "two"
        );
        assert!(!dst.path().join("gone.txt").exists());
    }

    #[test]
    fn delete_list_cannot_leave_the_repo() {
        let sol = TempDir::new("sol").unwrap();
        for bad in ["../x", "/etc/passwd", "a/../../x"] {
            std::fs::write(sol.path().join("delete.txt"), bad).unwrap();
            let solution = Solution {
                label: "bad".into(),
                files: None,
                answer: None,
                delete: Some(sol.path().join("delete.txt")),
                run: None,
            };
            assert!(apply_solution(&solution, sol.path()).is_err(), "{bad}");
        }
    }

    #[test]
    fn temp_dirs_are_removed_unless_kept() {
        let gone = TempDir::new("gone").unwrap();
        let path = gone.path().to_path_buf();
        drop(gone);
        assert!(!path.exists());
        let mut kept = TempDir::new("kept").unwrap();
        kept.keep();
        let path = kept.path().to_path_buf();
        drop(kept);
        assert!(path.exists());
        std::fs::remove_dir_all(path).unwrap();
    }
}
