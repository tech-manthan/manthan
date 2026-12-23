//! Unix: file modes, `statvfs`, device and inode numbers. No unsafe code (`rustix`).

use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::Path;

use crate::fs::{Access, FileId};

pub(crate) fn create_private_dir_all(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

pub(crate) fn restrict(path: &Path, dir: bool) -> io::Result<()> {
    std::fs::set_permissions(
        path,
        Permissions::from_mode(if dir { 0o700 } else { 0o600 }),
    )
}

pub(crate) fn open_private(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    options.mode(0o600).open(path)
}

#[allow(clippy::verbose_bit_mask)] // `& 0o077 == 0` says "no group or other bits"
pub(crate) fn access(path: &Path) -> io::Result<Access> {
    let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
    Ok(Access {
        private: mode & 0o077 == 0,
        detail: format!("mode {mode:o}"),
    })
}

pub(crate) fn others_can_write(path: &Path) -> io::Result<bool> {
    Ok(std::fs::metadata(path)?.permissions().mode() & 0o022 != 0)
}

pub(crate) fn fix_command(path: &Path, dir: bool) -> String {
    format!("chmod {} {}", if dir { 700 } else { 600 }, path.display())
}

pub(crate) fn no_follow(options: &mut OpenOptions) {
    // O_NOFOLLOW fits in an i32 on every Unix.
    options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed());
}

pub(crate) fn is_executable(meta: &std::fs::Metadata, _path: &Path) -> bool {
    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

pub(crate) fn file_id(path: &Path) -> io::Result<FileId> {
    let meta = std::fs::symlink_metadata(path)?;
    Ok(FileId {
        volume: meta.dev(),
        index: u128::from(meta.ino()),
    })
}

pub(crate) fn available_space(path: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(path).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

#[cfg(any(test, feature = "test-util"))]
pub(crate) fn loosen(path: &Path) -> io::Result<()> {
    let dir = std::fs::metadata(path)?.is_dir();
    std::fs::set_permissions(
        path,
        Permissions::from_mode(if dir { 0o755 } else { 0o644 }),
    )
}
