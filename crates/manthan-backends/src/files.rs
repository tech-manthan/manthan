//! Model files: where they may live (T-SIDE-05) and what they must contain (T-SIDE-04).

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

/// Why a model file was refused. The texts never hold a resolved path.
#[derive(thiserror::Error, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelFileError {
    /// Absolute, has `..`, a control character, or is empty.
    #[error("model path must be relative to the models directory and may not leave it")]
    InvalidPath,
    /// It is not there, or is not a regular file.
    #[error("model file not found")]
    NotFound,
    /// Its SHA-256 is not the configured one.
    #[error("model file checksum does not match")]
    ChecksumMismatch,
    /// Reading failed.
    #[error("model file could not be read")]
    Unreadable,
    /// The load was cancelled.
    #[error("cancelled")]
    Cancelled,
}

/// The check on write: needs no file, so the admin API can call it before the file exists.
pub fn check_model_path(path: &str) -> Result<(), ModelFileError> {
    let only_names = Path::new(path)
        .components()
        .all(|c| matches!(c, Component::Normal(_)));
    let odd = |c: char| c.is_control() || c == '\\' || c == '%';
    if path.is_empty() || !only_names || path.contains(odd) {
        return Err(ModelFileError::InvalidPath);
    }
    Ok(())
}

/// The check at load: resolves symlinks, then requires a regular file inside `models_dir`.
pub fn resolve_model_path(models_dir: &Path, path: &str) -> Result<PathBuf, ModelFileError> {
    check_model_path(path)?;
    let canonical = |p: &Path| p.canonicalize().map_err(|_| ModelFileError::NotFound);
    let root = canonical(models_dir)?;
    let file = canonical(&root.join(path))?;
    if !file.starts_with(&root) {
        return Err(ModelFileError::InvalidPath);
    }
    if !file.is_file() {
        return Err(ModelFileError::NotFound);
    }
    Ok(file)
}

/// Hashes the file and compares. Blocking: run it on a blocking thread.
pub(crate) fn verify_sha256(
    path: &Path,
    expected: &str,
    cancel: &CancellationToken,
) -> Result<(), ModelFileError> {
    let mut file = File::open(path).map_err(|_| ModelFileError::Unreadable)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        if cancel.is_cancelled() {
            return Err(ModelFileError::Cancelled);
        }
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ModelFileError::Unreadable),
        }
    }
    if hex(&hasher.finalize()).eq_ignore_ascii_case(expected.trim()) {
        Ok(())
    } else {
        Err(ModelFileError::ChecksumMismatch)
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unix only: creating symlinks needs a privilege (or developer mode) on Windows.
    #[cfg(unix)]
    #[test]
    fn paths_may_not_leave_the_models_dir() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let models = tmp.path().join("models");
        std::fs::create_dir_all(models.join("sub")).unwrap();
        std::fs::write(models.join("sub/a.gguf"), "x").unwrap();
        std::fs::write(tmp.path().join("secret"), "x").unwrap();
        symlink(tmp.path().join("secret"), models.join("out.gguf")).unwrap();
        symlink(tmp.path(), models.join("outdir")).unwrap();
        symlink(models.join("sub/a.gguf"), models.join("in.gguf")).unwrap();

        let resolve = |p: &str| resolve_model_path(&models, p);
        let inside = models.join("sub/a.gguf").canonicalize().unwrap();
        assert_eq!(resolve("sub/a.gguf"), Ok(inside.clone()));
        assert_eq!(resolve("in.gguf"), Ok(inside));
        for bad in [
            "../secret",
            "/etc/hosts",
            "sub/../../secret",
            "%2e%2e/x.gguf",
            "a\0b",
            "",
            ".",
            "out.gguf",
            "outdir/secret",
        ] {
            assert_eq!(resolve(bad), Err(ModelFileError::InvalidPath), "{bad:?}");
        }
        assert_eq!(resolve("sub"), Err(ModelFileError::NotFound));
        assert_eq!(resolve("none.gguf"), Err(ModelFileError::NotFound));
    }

    #[test]
    fn checksums_are_compared() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("f");
        std::fs::write(&file, "abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let verify = |sum: &str| verify_sha256(&file, sum, &CancellationToken::new());
        assert_eq!(verify(abc), Ok(()));
        assert_eq!(verify(&abc.to_uppercase()), Ok(()));
        assert_eq!(
            verify(&abc.replace('b', "c")),
            Err(ModelFileError::ChecksumMismatch)
        );
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            verify_sha256(&file, abc, &cancel),
            Err(ModelFileError::Cancelled)
        );
    }
}
