//! The shadow repository: a bare git repository per project under the Manthan home that holds
//! checkpoint contents. Only the `git` program touches it, always with `GIT_DIR` set to it and
//! every inherited `GIT_*` variable removed, so the project's own `.git` is never read or
//! written. No work tree is used: file contents go in with `hash-object --stdin` and come back
//! with `cat-file`, so git never sees project paths at all.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::AsyncWriteExt as _;

/// Why a git command failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ShadowError {
    /// `git` could not be started (not installed, not on `PATH`).
    #[error("could not run git: {0}")]
    NoGit(String),
    /// A git command failed.
    #[error("git {command} failed: {message}")]
    Failed {
        /// The subcommand.
        command: String,
        /// Its error output, shortened.
        message: String,
    },
    /// Git answered something this module cannot read.
    #[error("unexpected answer from git {command}: {message}")]
    Unreadable {
        /// The subcommand.
        command: String,
        /// What is wrong.
        message: String,
    },
}

/// The null device, for `GIT_CONFIG_GLOBAL` (no user configuration applies).
#[cfg(windows)]
const NULL_DEVICE: &str = "NUL";
#[cfg(not(windows))]
const NULL_DEVICE: &str = "/dev/null";

/// Settings every command runs with, whatever the user's git configuration says.
const CONFIG: &[&str] = &[
    "core.autocrlf=false",
    "core.safecrlf=false",
    "core.fsmonitor=false",
    "core.bigFileThreshold=512m",
    "gc.auto=0",
    "commit.gpgSign=false",
    "maintenance.auto=false",
];

/// Most bytes of git's error output kept in an error.
const MAX_ERROR_CHARS: usize = 400;

/// A bare repository at `dir`.
#[derive(Debug, Clone)]
pub(crate) struct Shadow {
    dir: PathBuf,
    git: OsString,
}

impl Shadow {
    /// The repository at `dir`, created (bare) if it does not exist yet. The parent
    /// directory must exist.
    pub(crate) async fn open(dir: &Path) -> Result<Self, ShadowError> {
        Self::open_with(dir, OsString::from("git")).await
    }

    /// [`Shadow::open`] with another `git` program (tests use a missing one).
    pub(crate) async fn open_with(dir: &Path, git: OsString) -> Result<Self, ShadowError> {
        let dir = without_verbatim_prefix(dir);
        let shadow = Self {
            dir: dir.clone(),
            git,
        };
        if !dir.join("HEAD").is_file() {
            let mut cmd = shadow.command(false);
            cmd.arg("init").arg("--bare").arg("--quiet").arg(&dir);
            shadow.output(cmd, "init", None).await?;
        }
        Ok(shadow)
    }

    /// The repository directory.
    #[cfg(test)]
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    fn command(&self, with_dir: bool) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.git);
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(name);
            }
        }
        if with_dir {
            cmd.env("GIT_DIR", &self.dir).current_dir(&self.dir);
        } else if let Some(parent) = self.dir.parent() {
            cmd.current_dir(parent);
        }
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "manthan")
            .env("GIT_AUTHOR_EMAIL", "manthan@localhost")
            .env("GIT_COMMITTER_NAME", "manthan")
            .env("GIT_COMMITTER_EMAIL", "manthan@localhost")
            .env("LC_ALL", "C");
        for setting in CONFIG {
            cmd.arg("-c").arg(setting);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }

    async fn output(
        &self,
        mut cmd: tokio::process::Command,
        name: &str,
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, ShadowError> {
        if input.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().map_err(|e| ShadowError::NoGit(e.to_string()))?;
        if let Some(bytes) = input {
            let mut stdin = child.stdin.take().ok_or_else(|| ShadowError::Failed {
                command: name.to_owned(),
                message: "no standard input".to_owned(),
            })?;
            // Writing and reading at once: git may answer before it read everything.
            let bytes = bytes.to_vec();
            let writer = tokio::spawn(async move {
                let result = stdin.write_all(&bytes).await;
                drop(stdin);
                result
            });
            let out = child
                .wait_with_output()
                .await
                .map_err(|e| failed(name, &e.to_string()))?;
            if let Ok(Err(e)) = writer.await
                && out.status.success()
            {
                return Err(failed(name, &e.to_string()));
            }
            return finish(name, out);
        }
        let out = child
            .wait_with_output()
            .await
            .map_err(|e| failed(name, &e.to_string()))?;
        finish(name, out)
    }

    async fn run(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, ShadowError> {
        let mut cmd = self.command(true);
        cmd.args(args);
        self.output(cmd, args.first().copied().unwrap_or("git"), input)
            .await
    }

    /// Stores `bytes` as a blob; its id.
    pub(crate) async fn store(&self, bytes: &[u8]) -> Result<String, ShadowError> {
        let out = self
            .run(
                &["hash-object", "-w", "--no-filters", "--stdin"],
                Some(bytes),
            )
            .await?;
        object_id("hash-object", &out)
    }

    /// The content of a blob.
    pub(crate) async fn blob(&self, id: &str) -> Result<Vec<u8>, ShadowError> {
        check_id("cat-file", id)?;
        self.run(&["cat-file", "blob", id], None).await
    }

    /// The content of the file `path` of `commit`'s tree.
    pub(crate) async fn file_of(&self, commit: &str, path: &str) -> Result<Vec<u8>, ShadowError> {
        check_id("cat-file", commit)?;
        self.run(&["cat-file", "blob", &format!("{commit}:{path}")], None)
            .await
    }

    /// A commit whose tree holds `entries` (`path`, blob id; paths made of plain names joined
    /// by `/`), with `parent` as its parent; its id.
    pub(crate) async fn commit(
        &self,
        entries: &[(String, String)],
        parent: Option<&str>,
        message: &str,
    ) -> Result<String, ShadowError> {
        // A private index file, so commits of several threads never share one.
        let index = self.dir.join(format!("index-{}", unique()));
        let result = self.commit_with(&index, entries, parent, message).await;
        let _ = tokio::fs::remove_file(&index).await;
        result
    }

    async fn commit_with(
        &self,
        index: &Path,
        entries: &[(String, String)],
        parent: Option<&str>,
        message: &str,
    ) -> Result<String, ShadowError> {
        let mut info = Vec::new();
        for (path, id) in entries {
            check_id("update-index", id)?;
            if path.is_empty() || path.contains(['\0', '\n']) {
                return Err(failed("update-index", &format!("bad tree path {path:?}")));
            }
            info.extend_from_slice(format!("100644 {id}\t{path}").as_bytes());
            info.push(0);
        }
        let mut cmd = self.command(true);
        cmd.env("GIT_INDEX_FILE", index)
            .args(["update-index", "--add", "-z", "--index-info"]);
        self.output(cmd, "update-index", Some(&info)).await?;
        let mut cmd = self.command(true);
        cmd.env("GIT_INDEX_FILE", index).arg("write-tree");
        let tree = object_id("write-tree", &self.output(cmd, "write-tree", None).await?)?;
        let mut args = vec!["commit-tree", tree.as_str(), "-m", message];
        if let Some(parent) = parent {
            check_id("commit-tree", parent)?;
            args.extend(["-p", parent]);
        }
        let out = self.run(&args, None).await?;
        object_id("commit-tree", &out)
    }

    /// Points `name` (under `refs/`) at `commit`, so it is kept.
    pub(crate) async fn set_ref(&self, name: &str, commit: &str) -> Result<(), ShadowError> {
        check_id("update-ref", commit)?;
        self.run(&["update-ref", name, commit], None).await?;
        Ok(())
    }

    /// Removes refs (missing ones are fine).
    pub(crate) async fn delete_refs(&self, names: &[String]) -> Result<(), ShadowError> {
        if names.is_empty() {
            return Ok(());
        }
        let mut input = String::from("start\n");
        for name in names {
            input.push_str("delete ");
            input.push_str(name);
            input.push('\n');
        }
        input.push_str("commit\n");
        self.run(&["update-ref", "--stdin"], Some(input.as_bytes()))
            .await?;
        Ok(())
    }

    /// Deletes objects no ref keeps any more and that are older than two hours (newer ones may
    /// belong to a checkpoint another thread is writing right now).
    pub(crate) async fn prune(&self) -> Result<(), ShadowError> {
        self.run(&["prune", "--expire=2.hours.ago"], None).await?;
        Ok(())
    }
}

/// `dir` without the `\\?\` prefix Windows gives resolved paths (a home under a resolved
/// temporary folder has it), which git on Windows does not take in every command.
fn without_verbatim_prefix(dir: &Path) -> PathBuf {
    match dir.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if cfg!(windows) && rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => dir.to_owned(),
    }
}

fn failed(command: &str, message: &str) -> ShadowError {
    ShadowError::Failed {
        command: command.to_owned(),
        message: shorten(message),
    }
}

fn shorten(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_ERROR_CHARS {
        return text.to_owned();
    }
    let head: String = text.chars().take(MAX_ERROR_CHARS).collect();
    format!("{head}...")
}

fn finish(name: &str, out: std::process::Output) -> Result<Vec<u8>, ShadowError> {
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let message = String::from_utf8_lossy(&out.stderr).into_owned();
        Err(failed(
            name,
            if message.trim().is_empty() {
                "no error output"
            } else {
                &message
            },
        ))
    }
}

/// A hex object id (SHA-1 or SHA-256).
fn is_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn check_id(command: &str, id: &str) -> Result<(), ShadowError> {
    if is_id(id) {
        Ok(())
    } else {
        Err(ShadowError::Unreadable {
            command: command.to_owned(),
            message: format!("{id:?} is not an object id"),
        })
    }
}

fn object_id(command: &str, out: &[u8]) -> Result<String, ShadowError> {
    let text = String::from_utf8_lossy(out).trim().to_owned();
    if is_id(&text) {
        Ok(text)
    } else {
        Err(ShadowError::Unreadable {
            command: command.to_owned(),
            message: shorten(&text),
        })
    }
}

/// A name no other index file of this process or another one has right now.
fn unique() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn blobs_commits_and_refs_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shadow");
        let shadow = Shadow::open(&repo).await.unwrap();
        assert!(repo.join("HEAD").is_file());
        // Opening again keeps it.
        let shadow2 = Shadow::open(&repo).await.unwrap();
        assert_eq!(shadow2.dir(), shadow.dir());

        let binary: Vec<u8> = (0..=255u8).cycle().take(10_000).collect();
        let a = shadow.store(b"hello\r\nworld\n").await.unwrap();
        let b = shadow.store(&binary).await.unwrap();
        let empty = shadow.store(b"").await.unwrap();
        assert_eq!(shadow.blob(&a).await.unwrap(), b"hello\r\nworld\n");
        assert_eq!(shadow.blob(&b).await.unwrap(), binary);
        assert_eq!(shadow.blob(&empty).await.unwrap(), b"");

        let manifest = shadow.store(b"{}").await.unwrap();
        let entries = vec![
            ("manifest.json".to_owned(), manifest.clone()),
            (format!("blobs/{a}"), a.clone()),
            (format!("blobs/{b}"), b.clone()),
        ];
        let first = shadow.commit(&entries, None, "one").await.unwrap();
        let second = shadow
            .commit(&entries[..1], Some(&first), "two")
            .await
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(
            shadow.file_of(&first, "manifest.json").await.unwrap(),
            b"{}"
        );
        assert_eq!(
            shadow.file_of(&first, &format!("blobs/{b}")).await.unwrap(),
            binary
        );
        assert!(
            shadow
                .file_of(&second, &format!("blobs/{b}"))
                .await
                .is_err()
        );
        // No index file is left behind.
        let leftovers: Vec<_> = std::fs::read_dir(&repo)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("index-"))
            .collect();
        assert!(leftovers.is_empty());

        shadow.set_ref("refs/manthan/t/a", &first).await.unwrap();
        shadow.set_ref("refs/manthan/t/b", &second).await.unwrap();
        shadow
            .delete_refs(&[
                "refs/manthan/t/a".to_owned(),
                "refs/manthan/t/gone".to_owned(),
            ])
            .await
            .unwrap();
        shadow.delete_refs(&[]).await.unwrap();
        shadow.prune().await.unwrap();
        // Recent objects survive a prune even when nothing keeps them.
        assert_eq!(shadow.blob(&b).await.unwrap(), binary);
    }

    #[tokio::test]
    async fn bad_ids_and_paths_are_refused_before_git_runs() {
        let dir = tempfile::tempdir().unwrap();
        let shadow = Shadow::open(&dir.path().join("s")).await.unwrap();
        assert!(matches!(
            shadow.blob("HEAD").await,
            Err(ShadowError::Unreadable { .. })
        ));
        assert!(shadow.blob("--help").await.is_err());
        let id = shadow.store(b"x").await.unwrap();
        assert!(
            shadow
                .commit(&[("a\nb".to_owned(), id.clone())], None, "m")
                .await
                .is_err()
        );
        assert!(
            shadow
                .commit(&[(String::new(), id)], None, "m")
                .await
                .is_err()
        );
        let missing = "0".repeat(40);
        assert!(matches!(
            shadow.blob(&missing).await,
            Err(ShadowError::Failed { .. })
        ));
    }

    #[tokio::test]
    async fn a_missing_git_program_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let err = Shadow::open_with(
            &dir.path().join("s"),
            OsString::from("manthan-no-such-git-program"),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ShadowError::NoGit(_)), "{err:?}");
    }

    #[test]
    fn ids_and_messages() {
        assert!(is_id(&"a".repeat(40)) && is_id(&"0".repeat(64)));
        assert!(!is_id("abc") && !is_id(&"g".repeat(40)));
        assert_eq!(shorten("  x  "), "x");
        assert!(shorten(&"y".repeat(1_000)).ends_with("..."));
    }
}
