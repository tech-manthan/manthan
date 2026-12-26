//! The job runner: fetch or link each file into `.partial/<job>/`, check size, SHA-256 and the
//! GGUF magic, rename into place, then register (T-CAT-03, T-CAT-05, T-CAT-06).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use manthan_db::{DownloadFile, DownloadRow, DownloadSource, DownloadStatus, RepoError};
use reqwest::StatusCode;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{Catalog, CatalogError, RegisterModel, lock, ollama};

const ATTEMPTS: u32 = 3;
const PROGRESS_EVERY: Duration = Duration::from_secs(1);

/// Why a job failed: an api.md job error code and a message without paths or secrets.
#[derive(Debug)]
struct Fail(&'static str, String);

impl Fail {
    fn io(what: &str) -> Self {
        Self("io_error", format!("{what} failed"))
    }
}

impl From<RepoError> for Fail {
    fn from(e: RepoError) -> Self {
        Self("io_error", format!("database: {e}"))
    }
}

impl From<CatalogError> for Fail {
    fn from(e: CatalogError) -> Self {
        let code = match &e {
            CatalogError::Upstream(m) if m.starts_with(crate::hf::REDIRECT_REFUSED) => {
                "redirect_refused"
            }
            CatalogError::TooLarge { .. } => "too_large",
            CatalogError::InsufficientStorage { .. } => "insufficient_storage",
            CatalogError::Disabled(_) => "feature_disabled",
            _ => "upstream_error",
        };
        Self(code, e.to_string())
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// SHA-256 and the first 4 bytes. Blocking.
fn hash_file(path: &Path, cancel: &CancellationToken) -> Result<(String, [u8; 4]), Fail> {
    let mut file = open_regular_nofollow(path).ok_or_else(|| Fail::io("reading the file"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    let mut head = [0; 4];
    let mut seen = 0usize;
    loop {
        if cancel.is_cancelled() {
            return Err(Fail("cancelled", "Cancelled.".to_owned()));
        }
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if seen < 4 {
                    let take = (4 - seen).min(n);
                    head[seen..seen + take].copy_from_slice(&buf[..take]);
                    seen += take;
                }
                hasher.update(&buf[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(Fail::io("reading the file")),
        }
    }
    Ok((hex(&hasher.finalize()), head))
}

/// Moves a verified file into place without ever replacing what is there: a hard link fails
/// when the target exists (on every platform), then the partial name is removed. Where links
/// are not supported, a rename after a fresh existence check (review L8: `rename` replaces an
/// existing file on Unix, and Windows refuses or replaces depending on the call).
fn place(part: &Path, target: &Path, shown: &str) -> Result<(), Fail> {
    let exists = || {
        Fail(
            "already_exists",
            format!("A file appeared at {shown} during the download."),
        )
    };
    match std::fs::hard_link(part, target) {
        Ok(()) => {
            let _ = std::fs::remove_file(part);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(exists()),
        Err(_) => {
            if std::fs::symlink_metadata(target).is_ok() {
                return Err(exists());
            }
            std::fs::rename(part, target).map_err(|_| Fail::io("moving the file into place"))
        }
    }
}

/// `bytes <start>-<end>/<total>` → `(start, total)`, with `end = total - 1`.
fn content_range(value: Option<&str>) -> Option<(u64, u64)> {
    let rest = value?.trim().strip_prefix("bytes ")?;
    let (span, total) = rest.split_once('/')?;
    let (start, end) = span.split_once('-')?;
    let (start, end, total) = (
        start.parse::<u64>().ok()?,
        end.parse::<u64>().ok()?,
        total.parse::<u64>().ok()?,
    );
    (start <= end && end.checked_add(1) == Some(total)).then_some((start, total))
}

/// Opens a partial file for writing under an exclusive lock, so two runners can never write
/// the same file. Truncates only after the lock is held.
fn open_locked(path: &Path, append: bool) -> Result<tokio::fs::File, Fail> {
    // `read`: Windows locks (`LockFileEx`) need read or full write access, which an append-only
    // handle lacks.
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .append(append)
        .truncate(false)
        .open(path)
        .map_err(|_| Fail::io("opening the partial file"))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(Fail(
                "io_error",
                "Another process is writing this download.".to_owned(),
            ));
        }
        Err(std::fs::TryLockError::Error(_)) => return Err(Fail::io("locking the partial file")),
    }
    if !append {
        file.set_len(0)
            .map_err(|_| Fail::io("truncating the partial file"))?;
    }
    Ok(tokio::fs::File::from_std(file))
}

/// Opens `path` for reading only if it is a regular file, without following a final symlink;
/// the type is checked on the open handle.
fn open_regular_nofollow(path: &Path) -> Option<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    manthan_os::fs::no_follow(&mut options);
    let file = options.open(path).ok()?;
    file.metadata().ok()?.file_type().is_file().then_some(file)
}

/// Hard-links `blob` to `part` and checks the result: both regular files, one inode. On any
/// doubt the link is removed and the caller copies instead.
fn link_checked(blob: &Path, part: &Path) -> bool {
    let Ok(before) = std::fs::symlink_metadata(blob) else {
        return false;
    };
    if !before.file_type().is_file() || std::fs::hard_link(blob, part).is_err() {
        return false;
    }
    let ok = std::fs::symlink_metadata(part).is_ok_and(|after| after.file_type().is_file())
        && same_file(blob, part);
    if !ok {
        let _ = std::fs::remove_file(part);
    }
    ok
}

/// One file under two names (device and inode, or volume and file index on Windows).
fn same_file(a: &Path, b: &Path) -> bool {
    match (manthan_os::fs::file_id(a), manthan_os::fs::file_id(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn is_regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

impl Catalog {
    /// Starts the runner for a job (it waits for a slot while `queued`).
    pub(crate) fn spawn(self: &Arc<Self>, id: Uuid) {
        let token = CancellationToken::new();
        lock(&self.jobs).insert(id, token.clone());
        let this = self.clone();
        tokio::spawn(async move { this.run(id, token).await });
    }

    async fn run(self: Arc<Self>, id: Uuid, token: CancellationToken) {
        let permit = tokio::select! {
            p = self.slots.clone().acquire_owned() => p.ok(),
            () = token.cancelled() => None,
        };
        let result = match permit {
            Some(_permit) => match self.claim(id).await {
                Ok(true) => {
                    let beat = self.heartbeat(id, token.clone());
                    let result = self.process(id, &token).await;
                    beat.abort();
                    result
                }
                // Another runner holds the job; it reports progress through the same row.
                Ok(false) => {
                    tracing::info!(download = %id, "catalog job held by another runner");
                    lock(&self.jobs).remove(&id);
                    return;
                }
                Err(e) => Err(e),
            },
            None => Ok(()),
        };
        lock(&self.jobs).remove(&id);
        lock(&self.progress).remove(&id);
        if let Err(Fail(code, message)) = result {
            if token.is_cancelled() {
                return;
            }
            tracing::warn!(download = %id, code, "catalog download failed");
            let err = Some((code.to_owned(), message));
            let _ = self
                .repos
                .downloads
                .set_status(id, DownloadStatus::Failed, err, None, self.clock.now())
                .await;
            self.remove_partial(id).await;
        }
    }

    fn lease_until(&self) -> manthan_protocol::time::UnixMillis {
        let ms = i64::try_from(self.lease.as_millis()).unwrap_or(i64::MAX);
        manthan_protocol::time::UnixMillis(self.clock.now().0.saturating_add(ms))
    }

    async fn claim(&self, id: Uuid) -> Result<bool, Fail> {
        let until = self.lease_until();
        Ok(self
            .repos
            .downloads
            .claim(id, &self.runner, until, self.clock.now())
            .await?)
    }

    /// Renews the lease every third of it. When the job finished elsewhere (cancelled by the
    /// server while a CLI runs it) or another runner took it, cancels the local work.
    fn heartbeat(
        self: &Arc<Self>,
        id: Uuid,
        token: CancellationToken,
    ) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            let every = (this.lease / 3).max(Duration::from_millis(100));
            loop {
                tokio::time::sleep(every).await;
                match this
                    .repos
                    .downloads
                    .renew(id, &this.runner, this.lease_until())
                    .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::info!(download = %id, "catalog job lease lost; stopping");
                        token.cancel();
                        return;
                    }
                    Err(error) => tracing::warn!(download = %id, %error, "lease renewal failed"),
                }
            }
        })
    }

    async fn status(&self, id: Uuid, status: DownloadStatus) -> Result<(), Fail> {
        match self
            .repos
            .downloads
            .set_status(id, status, None, None, self.clock.now())
            .await
        {
            Ok(_) => Ok(()),
            // Cancelled meanwhile.
            Err(RepoError::Conflict(_)) => Err(Fail("cancelled", "Cancelled.".to_owned())),
            Err(e) => Err(e.into()),
        }
    }

    fn set_progress(&self, id: Uuid, bytes: u64) {
        lock(&self.progress).insert(id, bytes);
    }

    async fn process(&self, id: Uuid, token: &CancellationToken) -> Result<(), Fail> {
        let row = self.repos.downloads.get(id).await?;
        if row.status.is_finished() {
            return Ok(());
        }
        self.status(id, DownloadStatus::Running).await?;
        let partial = self.partial_dir(id);
        tokio::fs::create_dir_all(&partial)
            .await
            .map_err(|_| Fail::io("creating the partial directory"))?;
        let mut done = 0u64;
        for (n, file) in row.files.iter().enumerate() {
            let target = self.models_dir.join(&file.target);
            if std::fs::symlink_metadata(&target).is_ok() {
                // A FIFO or device there would hang the hash (review L2): check the type first.
                let same = is_regular(&target)
                    && self
                        .hash(&target, token)
                        .await
                        .is_ok_and(|(sha, _)| sha == file.sha256);
                if !same {
                    return Err(Fail(
                        "already_exists",
                        format!("A different file is already at {}.", file.target),
                    ));
                }
                done += file.size;
                self.set_progress(id, done);
                continue;
            }
            let part = partial.join(format!("{n}.part"));
            let have = std::fs::metadata(&part).map_or(0, |m| m.len());
            let to_write = match row.source {
                DownloadSource::HuggingFace => file.size.saturating_sub(have),
                // A copy needs the whole file; only a hard link (when enabled) needs none.
                DownloadSource::Ollama if self.links_ollama() => 0,
                DownloadSource::Ollama => file.size,
            };
            let total = row.bytes_total;
            self.check_space(total, to_write, Some(id)).await?;
            match row.source {
                DownloadSource::HuggingFace => self.fetch(&row, file, &part, done, token).await?,
                DownloadSource::Ollama => self.bring(&row, file, &part, done, token).await?,
            }
            self.status(id, DownloadStatus::Verifying).await?;
            let size = std::fs::metadata(&part).map_or(0, |m| m.len());
            let (sha, head) = self.hash(&part, token).await?;
            if size != file.size || sha != file.sha256 {
                let _ = std::fs::remove_file(&part);
                return Err(Fail(
                    "checksum_mismatch",
                    format!(
                        "{} does not match its SHA-256 or size; it was deleted.",
                        file.path
                    ),
                ));
            }
            if &head != crate::gguf::MAGIC {
                let _ = std::fs::remove_file(&part);
                return Err(Fail(
                    "not_gguf",
                    format!("{} is not a GGUF file; it was deleted.", file.path),
                ));
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|_| Fail::io("creating the target directory"))?;
            }
            place(&part, &target, &file.target)?;
            done += file.size;
            self.set_progress(id, done);
            self.repos
                .downloads
                .progress(id, done, self.clock.now())
                .await?;
            self.status(id, DownloadStatus::Running).await?;
        }
        self.remove_partial(id).await;
        self.status(id, DownloadStatus::Registering).await?;
        self.register(&row).await
    }

    /// The live model this job registered earlier: same name, `settings.origin.download_id` =
    /// this job.
    async fn registered_by(&self, row: &DownloadRow) -> Result<Option<Uuid>, Fail> {
        let job = manthan_protocol::ids::DownloadId::from_uuid(row.id).to_string();
        Ok(self
            .repos
            .models
            .list(false)
            .await?
            .into_iter()
            .find(|m| {
                m.name == row.model_name
                    && m.settings
                        .origin
                        .as_ref()
                        .and_then(|o| o["download_id"].as_str())
                        == Some(job.as_str())
            })
            .map(|m| m.id))
    }

    /// Registers the model of a job whose files are in place, and marks the job done.
    async fn register(&self, row: &DownloadRow) -> Result<(), Fail> {
        let id = row.id;
        let model_id = match self.registered_by(row).await? {
            // A retry (a restart or a lease takeover) after this job already registered its
            // model: done, not `register_failed` (review L3).
            Some(existing) => existing,
            None => self
                .registrar
                .register(row, register_body(row))
                .await
                .map_err(|m| Fail("register_failed", m))?,
        };
        match self
            .repos
            .downloads
            .set_status(
                id,
                DownloadStatus::Done,
                None,
                Some(model_id),
                self.clock.now(),
            )
            .await
        {
            Ok(_) => Ok(()),
            // Finished meanwhile (another runner, or a bug): the model exists, so say which.
            Err(RepoError::Conflict(_)) => {
                self.repos.downloads.set_model_id(id, model_id).await?;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    async fn hash(
        &self,
        path: &Path,
        token: &CancellationToken,
    ) -> Result<(String, [u8; 4]), Fail> {
        let (path, token) = (path.to_owned(), token.clone());
        tokio::task::spawn_blocking(move || hash_file(&path, &token))
            .await
            .map_err(|_| Fail::io("hashing"))?
    }

    /// Hugging Face: stream into `part`, resuming with Range.
    #[allow(clippy::too_many_lines)] // One linear sequence of checks.
    async fn fetch(
        &self,
        row: &DownloadRow,
        file: &DownloadFile,
        part: &PathBuf,
        before: u64,
        token: &CancellationToken,
    ) -> Result<(), Fail> {
        let mut last_error = Fail("upstream_error", "The download failed.".to_owned());
        for _ in 0..ATTEMPTS {
            if token.is_cancelled() {
                return Err(Fail("cancelled", "Cancelled.".to_owned()));
            }
            if std::fs::symlink_metadata(part).is_ok_and(|m| !m.file_type().is_file()) {
                return Err(Fail::io("the partial file is not a regular file"));
            }
            let mut have = std::fs::metadata(part).map_or(0, |m| m.len());
            if have > file.size {
                let _ = std::fs::remove_file(part);
                have = 0;
            }
            if have == file.size {
                return Ok(());
            }
            let resp = match self
                .hf
                .file(&row.repo, &row.revision, &file.path, have)
                .await
            {
                Ok(r) => r,
                Err(e @ CatalogError::Upstream(_))
                    if e.to_string().starts_with(crate::hf::REDIRECT_REFUSED) =>
                {
                    return Err(e.into());
                }
                Err(e) => {
                    last_error = e.into();
                    continue;
                }
            };
            let append = match resp.status() {
                StatusCode::PARTIAL_CONTENT if have > 0 => {
                    // Append only when the server sends exactly the rest of this file.
                    let range = resp
                        .headers()
                        .get(reqwest::header::CONTENT_RANGE)
                        .and_then(|v| v.to_str().ok());
                    if content_range(range) != Some((have, file.size)) {
                        tracing::warn!(download = %row.id, "resume answer has the wrong Content-Range; restarting the file");
                        let _ = std::fs::remove_file(part);
                        last_error = Fail(
                            "upstream_error",
                            "The download host resumed at the wrong place.".to_owned(),
                        );
                        continue;
                    }
                    true
                }
                StatusCode::OK => false,
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    return Err(Fail("upstream_error", "Hugging Face refused the file (gated: accept its terms and set catalog.hf.token).".to_owned()));
                }
                s => {
                    last_error = Fail(
                        "upstream_error",
                        format!("The download host answered {}.", s.as_u16()),
                    );
                    continue;
                }
            };
            let mut out = open_locked(part, append)?;
            let mut written = if append { have } else { 0 };
            let mut stream = resp.bytes_stream();
            let mut last = Instant::now();
            let ended = loop {
                let next = tokio::select! {
                    n = stream.next() => n,
                    () = token.cancelled() => return Err(Fail("cancelled", "Cancelled.".to_owned())),
                };
                match next {
                    None => break true,
                    Some(Err(_)) => break false,
                    Some(Ok(chunk)) => {
                        written += chunk.len() as u64;
                        if written > file.size {
                            let _ = std::fs::remove_file(part);
                            return Err(Fail(
                                "checksum_mismatch",
                                format!("{} is larger than expected; it was deleted.", file.path),
                            ));
                        }
                        out.write_all(&chunk)
                            .await
                            .map_err(|_| Fail::io("writing the partial file"))?;
                        self.set_progress(row.id, before + written);
                        if last.elapsed() >= PROGRESS_EVERY {
                            last = Instant::now();
                            let _ = self
                                .repos
                                .downloads
                                .progress(row.id, before + written, self.clock.now())
                                .await;
                        }
                    }
                }
            };
            out.flush()
                .await
                .map_err(|_| Fail::io("writing the partial file"))?;
            drop(out);
            if ended && written == file.size {
                return Ok(());
            }
            last_error = Fail("upstream_error", "The transfer stopped early.".to_owned());
        }
        Err(last_error)
    }

    /// Ollama: hard link the blob into `part`, or copy it. Never writes to the store.
    async fn bring(
        &self,
        row: &DownloadRow,
        file: &DownloadFile,
        part: &Path,
        before: u64,
        token: &CancellationToken,
    ) -> Result<(), Fail> {
        let dir = self
            .ollama_dir
            .clone()
            .ok_or_else(|| Fail::io("finding the Ollama store"))?;
        let blob = ollama::blob_path(&dir, &file.sha256);
        let _ = std::fs::remove_file(part);
        if self.hard_link && link_checked(&blob, part) {
            tracing::info!(download = %row.id, "ollama blob hard-linked");
            return Ok(());
        }
        // Opened without following links and checked on the open handle, so the file copied
        // is the one checked (no gap between the check and the use).
        let src = open_regular_nofollow(&blob).ok_or_else(|| {
            Fail(
                "io_error",
                "The Ollama blob is missing or is not a regular file.".to_owned(),
            )
        })?;
        let mut src = tokio::fs::File::from_std(src);
        let mut out = open_locked(part, false)?;
        let mut buf = vec![0; 1 << 20];
        let mut written = 0u64;
        loop {
            if token.is_cancelled() {
                return Err(Fail("cancelled", "Cancelled.".to_owned()));
            }
            let n = tokio::io::AsyncReadExt::read(&mut src, &mut buf)
                .await
                .map_err(|_| Fail::io("reading the Ollama blob"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .await
                .map_err(|_| Fail::io("writing the copy"))?;
            written += n as u64;
            self.set_progress(row.id, before + written);
        }
        out.flush()
            .await
            .map_err(|_| Fail::io("writing the copy"))?;
        tracing::info!(download = %row.id, "ollama blob copied");
        Ok(())
    }
}

/// The `POST /admin/models` body and `settings.origin` for a finished job.
fn register_body(row: &DownloadRow) -> RegisterModel {
    let req = &row.request;
    let model = row.files.iter().find(|f| f.kind == "model");
    let mmproj = row.files.iter().find(|f| f.kind == "mmproj");
    let ctx = req["ctx_size"].as_u64().unwrap_or(8192);
    let total: u64 = row.files.iter().map(|f| f.size).sum();
    let slots = u32::try_from(req["parallel"].as_u64().unwrap_or(1)).unwrap_or(u32::MAX);
    let kv = manthan_flags::kv_tokens(u32::try_from(ctx).unwrap_or(u32::MAX), slots);
    let estimate = manthan_flags::estimate_memory_mb(total, kv);
    let mut settings = json!({ "memory_estimate_mb": estimate });
    if let Some(m) = mmproj {
        settings["mmproj_sha256"] = json!(m.sha256);
    }
    // Every shard's hash, not only the first one's (review L10).
    let shards: Vec<_> = row
        .files
        .iter()
        .filter(|f| f.kind == "model")
        .map(|f| json!({"path": f.target, "sha256": f.sha256}))
        .collect();
    if shards.len() > 1 {
        settings["shards"] = json!(shards);
    }
    let body = json!({
        "name": row.model_name,
        "display_name": req["display_name"].as_str().unwrap_or(&row.model_name),
        "backend": "llama_server",
        "capabilities": if req["capabilities"].is_array() { req["capabilities"].clone() } else { json!(["chat", "completions"]) },
        "path": model.map(|f| f.target.clone()),
        "sha256": model.map(|f| f.sha256.clone()),
        "mmproj_path": mmproj.map(|f| f.target.clone()),
        "ctx_size": ctx,
        "parallel": req["parallel"].as_u64().unwrap_or(1),
        "max_output_tokens": req["max_output_tokens"].as_u64().unwrap_or(4096.min(ctx)),
        "load_mode": "on_demand",
        "settings": settings,
    });
    let origin = json!({
        "kind": row.source.as_str(),
        "repo": row.repo,
        "revision": row.revision,
        "files": row.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
        "license": row.license,
        "license_accepted_by": row.created_by.map(|u| manthan_protocol::ids::UserId::from_uuid(u).to_string()),
        "license_accepted_at": row.created_at.as_secs(),
        "download_id": manthan_protocol::ids::DownloadId::from_uuid(row.id).to_string(),
    });
    RegisterModel {
        body,
        origin,
        load: req["load"].as_bool().unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second writer cannot open a partial file another one holds, and does not
    /// truncate it while trying.
    #[test]
    fn partial_files_have_one_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("0.part");
        std::fs::write(&path, b"GGUF1234").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let first = open_locked(&path, true).unwrap();
            let second = open_locked(&path, false).unwrap_err();
            assert_eq!(second.0, "io_error");
            // Windows locks are mandatory: the content can be read only once the lock is gone.
            drop(first);
            assert_eq!(std::fs::read(&path).unwrap(), b"GGUF1234");
            assert!(open_locked(&path, false).is_ok());
        });
    }

    /// The copy path opens the blob without following a symlink and checks the
    /// open handle; a checked link is one inode, and anything else is undone.
    #[cfg(unix)]
    #[test]
    fn blobs_are_opened_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::write(&real, b"GGUF").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(open_regular_nofollow(&real).is_some());
        assert!(open_regular_nofollow(&link).is_none());
        assert!(open_regular_nofollow(dir.path()).is_none());
        let part = dir.path().join("0.part");
        assert!(!link_checked(&link, &part));
        assert!(!part.exists());
        assert!(link_checked(&real, &part));
    }

    #[test]
    fn content_ranges_are_parsed_strictly() {
        assert_eq!(content_range(Some("bytes 10-99/100")), Some((10, 100)));
        for bad in [
            "bytes 10-98/100",
            "bytes 10-99/*",
            "bytes */100",
            "10-99/100",
            "bytes 50-10/100",
            "",
        ] {
            assert_eq!(content_range(Some(bad)), None, "{bad}");
        }
        assert_eq!(content_range(None), None);
    }

    /// Review L8: a verified file never replaces one that appeared at the target meanwhile.
    #[test]
    fn placing_never_replaces_a_target() {
        let dir = tempfile::tempdir().unwrap();
        let (part, target) = (dir.path().join("0.part"), dir.path().join("m.gguf"));
        std::fs::write(&part, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        assert_eq!(
            place(&part, &target, "m.gguf").unwrap_err().0,
            "already_exists"
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        std::fs::remove_file(&target).unwrap();
        place(&part, &target, "m.gguf").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(!part.exists());
    }
}
