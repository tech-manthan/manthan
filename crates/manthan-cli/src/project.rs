//! The project a session works in: the git work tree containing the working directory, else
//! the working directory itself.

use std::path::{Path, PathBuf};

use crate::CliError;

/// Working directory and project root, both absolute and resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Where the user started `manthan`.
    pub cwd: PathBuf,
    /// The git work tree containing `cwd`, else `cwd`.
    pub root: PathBuf,
}

impl Project {
    /// The project around `cwd`.
    pub fn detect(cwd: &Path) -> Result<Self, CliError> {
        let cwd = std::fs::canonicalize(cwd).map_err(CliError::io(cwd))?;
        let root = cwd
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .unwrap_or(&cwd)
            .to_path_buf();
        Ok(Self { cwd, root })
    }

    /// The project around the process's current directory.
    pub fn current() -> Result<Self, CliError> {
        let cwd = std::env::current_dir().map_err(CliError::io("."))?;
        Self::detect(&cwd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_git_root_or_keeps_cwd() {
        let base =
            std::env::temp_dir().join(format!("manthan-cli-project-{}", crate::files::now_ms()));
        let inner = base.join("repo").join("src").join("deep");
        std::fs::create_dir_all(&inner).unwrap();
        let plain = Project::detect(&inner).unwrap();
        assert_eq!(plain.root, plain.cwd);
        std::fs::create_dir_all(base.join("repo").join(".git")).unwrap();
        let project = Project::detect(&inner).unwrap();
        assert_eq!(
            project.root,
            std::fs::canonicalize(base.join("repo")).unwrap()
        );
        assert!(project.cwd.ends_with("src/deep"));
        let _ = std::fs::remove_dir_all(base);
    }
}
