//! Worktree isolation: a subagent works in its own `git worktree` on a new branch, under the
//! Manthan home. A worktree left without changes is removed with its branch afterwards.

use std::path::{Path, PathBuf};

/// A worktree made for one subagent run.
#[derive(Debug, Clone)]
pub(crate) struct Worktree {
    /// The repository the worktree belongs to (its top folder).
    pub repo: PathBuf,
    /// The worktree's folder.
    pub path: PathBuf,
    /// Its branch.
    pub branch: String,
}

async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = tokio::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("could not run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Adds a worktree of the repository holding `project_root` at `path`, on branch `branch`
/// from the current commit.
pub(crate) async fn create(
    project_root: &Path,
    path: &Path,
    branch: &str,
) -> Result<Worktree, String> {
    let repo = PathBuf::from(
        git(project_root, &["rev-parse", "--show-toplevel"])
            .await
            .map_err(|_| format!("{} is not inside a git repository", project_root.display()))?,
    );
    git(&repo, &["rev-parse", "--verify", "HEAD"])
        .await
        .map_err(|_| "the repository has no commit yet".to_owned())?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    let target = path.to_string_lossy().into_owned();
    git(&repo, &["worktree", "add", "-b", branch, &target, "HEAD"]).await?;
    Ok(Worktree {
        repo,
        path: path.to_path_buf(),
        branch: branch.to_owned(),
    })
}

impl Worktree {
    /// The folder in the worktree matching `dir` of the original checkout. `dir` and the
    /// repository may be spelled differently (on Windows git prints `C:/x` for `C:\x`, or a long
    /// name for a short one), so both are compared resolved when they differ as written.
    pub(crate) fn map(&self, dir: &Path) -> PathBuf {
        let rel = dir
            .strip_prefix(&self.repo)
            .map(Path::to_path_buf)
            .or_else(|_| {
                resolved(dir)
                    .strip_prefix(resolved(&self.repo))
                    .map(Path::to_path_buf)
            });
        rel.map_or_else(|_| self.path.clone(), |rel| self.path.join(rel))
    }

    /// Removes the worktree and its branch when nothing changed (no edits, no commits);
    /// returns `true` when it was kept.
    pub(crate) async fn finish(&self, base: &str) -> Result<bool, String> {
        let status = git(&self.path, &["status", "--porcelain"]).await?;
        let head = git(&self.path, &["rev-parse", "HEAD"]).await?;
        if !status.is_empty() || head != base {
            return Ok(true);
        }
        let target = self.path.to_string_lossy().into_owned();
        git(&self.repo, &["worktree", "remove", "--force", &target]).await?;
        git(&self.repo, &["branch", "-D", &self.branch]).await?;
        Ok(false)
    }

    /// The commit the worktree started from.
    pub(crate) async fn head(&self) -> Result<String, String> {
        git(&self.path, &["rev-parse", "HEAD"]).await
    }
}

/// `path` with its longest existing part resolved (links, short names); the rest, which
/// does not exist yet, is added back as written.
fn resolved(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut existing = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            return missing.iter().rev().fold(real, |out, name| out.join(name));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name);
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q", "-b", "main"]);
        run(dir.path(), &["config", "user.email", "t@example.invalid"]);
        run(dir.path(), &["config", "user.name", "t"]);
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        run(dir.path(), &["add", "."]);
        run(dir.path(), &["commit", "-q", "-m", "init"]);
        dir
    }

    #[tokio::test]
    async fn an_unchanged_worktree_is_removed_and_a_changed_one_kept() {
        let repo = repo();
        let root = repo.path().canonicalize().unwrap();
        let home = tempfile::tempdir().unwrap();
        let wt = create(&root, &home.path().join("w1"), "manthan/agent-1")
            .await
            .unwrap();
        assert!(wt.path.join("a.txt").exists());
        assert_eq!(wt.map(&root.join("src")), wt.path.join("src"));
        let base = wt.head().await.unwrap();
        assert!(!wt.finish(&base).await.unwrap());
        assert!(!wt.path.exists());

        let wt = create(&root, &home.path().join("w2"), "manthan/agent-2")
            .await
            .unwrap();
        let base = wt.head().await.unwrap();
        std::fs::write(wt.path.join("b.txt"), "b").unwrap();
        assert!(wt.finish(&base).await.unwrap());
        assert!(wt.path.join("b.txt").exists());
        // The original checkout is untouched.
        assert!(!root.join("b.txt").exists());
    }

    #[tokio::test]
    async fn outside_a_repository_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let e = create(dir.path(), &dir.path().join("w"), "b")
            .await
            .unwrap_err();
        assert!(e.contains("not inside a git repository"), "{e}");
    }
}
