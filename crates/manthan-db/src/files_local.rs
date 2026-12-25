//! [`LocalFileStore`]: file bytes in a private directory on this machine (config
//! `files.store = "local"`, directory `files.dir`).
//!
//! Each blob is `{dir}/{last two characters of the key}/{key}`. A write goes to a fresh private
//! temporary file in `{dir}/.tmp`, is flushed to disk and only then renamed into place, so a
//! reader never sees half a file and a failed upload leaves nothing behind.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use futures::StreamExt as _;
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;

use crate::files::{ByteStream, FileStore, FileStoreError, StoredBlob};

/// Bytes read from disk at a time when serving a file.
const READ_CHUNK: usize = 64 * 1024;

/// File bytes in a local directory.
#[derive(Clone, Debug)]
pub struct LocalFileStore {
    dir: PathBuf,
}

impl LocalFileStore {
    /// Creates the directory (private) if it is missing.
    ///
    /// # Errors
    /// The directory cannot be created.
    pub fn open(dir: &Path) -> Result<Self, FileStoreError> {
        manthan_os::fs::create_private_dir_all(&dir.join(".tmp")).map_err(io)?;
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    /// Where a key lives. Keys are chosen by the server (a UUID); anything else is refused so a
    /// key can never name a path outside the directory.
    fn path(&self, key: &str) -> Result<PathBuf, FileStoreError> {
        let ok = (2..=128).contains(&key.len())
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !ok {
            return Err(FileStoreError::Io("invalid storage key".to_owned()));
        }
        Ok(self.dir.join(&key[key.len() - 2..]).join(key))
    }
}

/// The message keeps the kind only: an `io::Error` can carry the path.
#[allow(clippy::needless_pass_by_value)] // for `map_err`
fn io(error: std::io::Error) -> FileStoreError {
    FileStoreError::Io(error.kind().to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Removes the temporary file unless the write finished.
struct TempFile(Option<PathBuf>);

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[async_trait]
impl FileStore for LocalFileStore {
    async fn put(
        &self,
        key: &str,
        mut body: ByteStream,
        max_bytes: u64,
    ) -> Result<StoredBlob, FileStoreError> {
        let target = self.path(key)?;
        let name = format!(".tmp/{}", uuid::Uuid::now_v7().simple());
        let temp_path = self.dir.join(name);
        let open_path = temp_path.clone();
        let file = tokio::task::spawn_blocking(move || {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            manthan_os::fs::open_private(&mut options, &open_path)
        })
        .await
        .map_err(|_| FileStoreError::Io("interrupted".to_owned()))?
        .map_err(io)?;
        let mut temp = TempFile(Some(temp_path.clone()));
        let mut file = tokio::fs::File::from_std(file);
        let mut hasher = Sha256::new();
        let mut written = 0_u64;
        while let Some(chunk) = body.next().await {
            let chunk = chunk?;
            written += chunk.len() as u64;
            if written > max_bytes {
                return Err(FileStoreError::TooLarge { limit: max_bytes });
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(io)?;
        }
        file.sync_all().await.map_err(io)?;
        drop(file);
        if let Some(parent) = target.parent() {
            let parent = parent.to_path_buf();
            tokio::task::spawn_blocking(move || manthan_os::fs::create_private_dir_all(&parent))
                .await
                .map_err(|_| FileStoreError::Io("interrupted".to_owned()))?
                .map_err(io)?;
        }
        tokio::fs::rename(&temp_path, &target).await.map_err(io)?;
        temp.0 = None;
        Ok(StoredBlob {
            bytes: written,
            sha256: hex(&hasher.finalize()),
        })
    }

    async fn get(&self, key: &str) -> Result<ByteStream, FileStoreError> {
        let path = self.path(key)?;
        let file = match tokio::fs::File::open(&path).await {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(FileStoreError::NotFound);
            }
            Err(e) => return Err(io(e)),
        };
        let stream = tokio_util::io::ReaderStream::with_capacity(file, READ_CHUNK)
            .map(|chunk| chunk.map_err(io));
        Ok(Box::pin(stream))
    }

    async fn delete(&self, key: &str) -> Result<(), FileStoreError> {
        match tokio::fs::remove_file(self.path(key)?).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io(e)),
        }
    }

    async fn check(&self) -> Result<(), FileStoreError> {
        let meta = tokio::fs::metadata(self.dir.join(".tmp"))
            .await
            .map_err(io)?;
        if meta.is_dir() {
            Ok(())
        } else {
            Err(FileStoreError::Io("not a directory".to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(parts: &[&'static [u8]]) -> ByteStream {
        let items: Vec<Result<bytes::Bytes, FileStoreError>> = parts
            .iter()
            .map(|p| Ok(bytes::Bytes::from_static(p)))
            .collect();
        Box::pin(futures::stream::iter(items))
    }

    async fn read_all(store: &LocalFileStore, key: &str) -> Vec<u8> {
        let mut stream = store.get(key).await.unwrap();
        let mut all = Vec::new();
        while let Some(chunk) = stream.next().await {
            all.extend_from_slice(&chunk.unwrap());
        }
        all
    }

    #[tokio::test]
    async fn stores_reads_and_deletes_a_blob() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalFileStore::open(dir.path()).unwrap();
        store.check().await.unwrap();
        let key = uuid::Uuid::now_v7().to_string();
        let blob = store.put(&key, body(&[b"hello ", b"world"]), 100).await;
        let blob = blob.unwrap();
        assert_eq!(blob.bytes, 11);
        assert_eq!(
            blob.sha256,
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
        assert_eq!(read_all(&store, &key).await, b"hello world");
        store.delete(&key).await.unwrap();
        store.delete(&key).await.unwrap();
        assert!(matches!(
            store.get(&key).await.err(),
            Some(FileStoreError::NotFound)
        ));
    }

    #[tokio::test]
    async fn too_large_keeps_nothing_and_keys_cannot_escape() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalFileStore::open(dir.path()).unwrap();
        let key = uuid::Uuid::now_v7().to_string();
        let err = store.put(&key, body(&[b"0123", b"4567"]), 5).await;
        assert_eq!(err.unwrap_err(), FileStoreError::TooLarge { limit: 5 });
        assert!(matches!(
            store.get(&key).await.err(),
            Some(FileStoreError::NotFound)
        ));
        let leftovers = std::fs::read_dir(dir.path().join(".tmp")).unwrap().count();
        assert_eq!(leftovers, 0, "the temporary file is removed");
        for bad in ["../../etc/passwd", "a/b", "", "x", ".."] {
            assert!(store.put(bad, body(&[b"x"]), 5).await.is_err(), "{bad}");
            assert!(store.get(bad).await.is_err(), "{bad}");
        }
    }
}
