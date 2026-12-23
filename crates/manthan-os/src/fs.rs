//! Owner-only files and directories, and facts about the filesystem.
//!
//! "Private" means: on Unix, mode 0700 for a directory and 0600 for a file (no group or other
//! bits); on Windows, a protected DACL that grants access only to the current user, SYSTEM and
//! Administrators (config.md GAP-17). A private directory's entries are inherited by what is
//! created in it on Windows, as the mode is checked by the kernel on Unix.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use crate::imp;

/// Whether a file or directory is private, and how it is set, for messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    /// Nobody but the owner (and SYSTEM/Administrators on Windows) can open it.
    pub private: bool,
    /// `mode 644` on Unix; the extra principals on Windows.
    pub detail: String,
}

/// Identifies one file: two paths with the same id are hard links of one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    /// Device (Unix) or volume serial number (Windows).
    pub volume: u64,
    /// Inode (Unix) or file index (Windows).
    pub index: u128,
}

/// Creates `path` and any missing parents; each directory it creates is private. Existing
/// directories are left as they are.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    imp::create_private_dir_all(path)
}

/// Makes an existing directory private (`chmod 700`, or an owner-only inherited DACL).
pub fn restrict_dir(path: &Path) -> io::Result<()> {
    imp::restrict(path, true)
}

/// Makes an existing file private (`chmod 600`, or an owner-only DACL).
pub fn restrict_file(path: &Path) -> io::Result<()> {
    imp::restrict(path, false)
}

/// Opens `path` with `options`; a file this creates is private from the start on Unix (mode
/// 0600 at `open`) and right after `open` on Windows. An existing file keeps its permissions.
pub fn open_private(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    imp::open_private(options, path)
}

/// Writes `contents` to a new private file; fails if `path` exists.
pub fn write_new_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    open_private(&mut options, path)?.write_all(contents)
}

/// Whether `path` is private, following symlinks.
pub fn access(path: &Path) -> io::Result<Access> {
    imp::access(path)
}

/// Shorthand for `access(path)?.private`.
pub fn is_private(path: &Path) -> io::Result<bool> {
    Ok(access(path)?.private)
}

/// Whether users other than the owner may change `path` (Unix: group or other write bit;
/// Windows: any entry beyond the owner, SYSTEM and Administrators).
pub fn others_can_write(path: &Path) -> io::Result<bool> {
    imp::others_can_write(path)
}

/// The shell command that makes `path` private, for doctor's advice.
pub fn fix_command(path: &Path, dir: bool) -> String {
    imp::fix_command(path, dir)
}

/// Makes `options` open a symlink (or reparse point) itself instead of its target: `O_NOFOLLOW`
/// on Unix (the open fails), `FILE_FLAG_OPEN_REPARSE_POINT` on Windows (the handle is the link).
/// Check the handle's file type after the open.
pub fn no_follow(options: &mut OpenOptions) {
    imp::no_follow(options);
}

/// Whether `path` is a file this OS would run: an execute bit on Unix, a program extension
/// (`.exe`, `.com`, `.bat`, `.cmd`) on Windows.
pub fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| imp::is_executable(&meta, path))
}

/// The identity of `path` itself (a final symlink is not followed).
pub fn file_id(path: &Path) -> io::Result<FileId> {
    imp::file_id(path)
}

/// Whether `a` and `b` are on the same filesystem (hard links between them can work).
pub fn same_filesystem(a: &Path, b: &Path) -> bool {
    match (file_id(a), file_id(b)) {
        (Ok(x), Ok(y)) => x.volume == y.volume,
        _ => false,
    }
}

/// Bytes available to this user on the filesystem that holds `path`, or `None` where it cannot
/// be read.
pub fn available_space(path: &Path) -> Option<u64> {
    imp::available_space(path)
}

/// For tests: lets everyone read `path`, so a test can check that the server tightens it.
#[cfg(feature = "test-util")]
pub mod testing {
    use std::io;
    use std::path::Path;

    /// Unix: mode 644 (755 for a directory). Windows: an unprotected DACL that adds Everyone
    /// with read access.
    pub fn loosen(path: &Path) -> io::Result<()> {
        crate::imp::loosen(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_dirs_and_files_are_private_and_loose_ones_are_not() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a/b");
        create_private_dir_all(&dir).unwrap();
        assert!(is_private(&dir).unwrap(), "{:?}", access(&dir));
        assert!(
            is_private(&tmp.path().join("a")).unwrap(),
            "parents it made too"
        );
        let file = dir.join("f");
        write_new_private(&file, b"x").unwrap();
        assert!(is_private(&file).unwrap(), "{:?}", access(&file));
        assert!(write_new_private(&file, b"y").is_err(), "create_new");

        imp::loosen(&file).unwrap();
        let loose = access(&file).unwrap();
        assert!(!loose.private, "{loose:?}");
        assert!(others_can_write(&file).is_ok());
        restrict_file(&file).unwrap();
        assert!(is_private(&file).unwrap(), "{:?}", access(&file));

        imp::loosen(&dir).unwrap();
        assert!(!is_private(&dir).unwrap());
        restrict_dir(&dir).unwrap();
        assert!(is_private(&dir).unwrap(), "{:?}", access(&dir));
        assert!(fix_command(&dir, true).contains(&dir.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn unix_modes_are_exact() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = tmp.path().join("d");
        create_private_dir_all(&dir).unwrap();
        let file = dir.join("f");
        write_new_private(&file, b"x").unwrap();
        assert_eq!((mode(&dir), mode(&file)), (0o700, 0o600));
        assert_eq!(access(&file).unwrap().detail, "mode 600");
        assert_eq!(
            fix_command(&file, false),
            format!("chmod 600 {}", file.display())
        );
    }

    #[test]
    fn an_existing_file_keeps_its_permissions_when_opened() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("f");
        std::fs::write(&file, "x").unwrap();
        imp::loosen(&file).unwrap();
        let mut options = OpenOptions::new();
        open_private(options.append(true), &file).unwrap();
        assert!(!is_private(&file).unwrap());
    }

    #[test]
    fn file_ids_tell_hard_links_from_copies() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            tmp.path().join("a"),
            tmp.path().join("b"),
            tmp.path().join("c"),
        );
        std::fs::write(&a, "x").unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        std::fs::copy(&a, &c).unwrap();
        assert_eq!(file_id(&a).unwrap(), file_id(&b).unwrap());
        assert_ne!(file_id(&a).unwrap(), file_id(&c).unwrap());
        assert!(same_filesystem(&a, tmp.path()));
        assert!(!same_filesystem(&a, &tmp.path().join("missing")));
    }

    #[test]
    fn no_follow_does_not_open_a_link_target() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::write(&real, "x").unwrap();
        let open = |p: &Path| {
            let mut options = OpenOptions::new();
            options.read(true);
            no_follow(&mut options);
            options.open(p).ok().and_then(|f| f.metadata().ok())
        };
        assert!(open(&real).is_some_and(|m| m.is_file()));
        let link = tmp.path().join("link");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&real, &link).is_ok();
        // Symlinks need a privilege or developer mode on Windows; skip the link half without.
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&real, &link).is_ok();
        if made {
            assert!(!open(&link).is_some_and(|m| m.is_file()));
            assert_ne!(file_id(&link).unwrap(), file_id(&real).unwrap());
        }
    }

    #[test]
    fn free_space_is_measured() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(available_space(tmp.path()).is_some_and(|b| b > 0));
    }

    #[test]
    fn programs_are_executable_and_data_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data.txt");
        std::fs::write(&data, "x").unwrap();
        assert!(!is_executable(&data));
        assert!(!is_executable(tmp.path()));
        assert!(is_executable(&std::env::current_exe().unwrap()));
    }
}
