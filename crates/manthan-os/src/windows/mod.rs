//! Windows: owner-only DACLs and named pipes, free disk space, file identity, memory size and Job
//! Objects, through `windows-sys`.
//!
//! This is the only module in the workspace with `unsafe` code (README.md, ADR-0017). Every block
//! is one Win32 call (or reads memory such a call just returned), with the reason it is sound next
//! to it. The SDDL text these calls produce and consume is built and checked in `crate::sddl`,
//! which has no unsafe code and is tested on every OS.
#![allow(unsafe_code)]

pub(crate) mod app_container;
pub(crate) mod job;
pub(crate) mod pipe;

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
use std::ptr;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
    GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
    OBJECT_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    TOKEN_QUERY, TOKEN_USER, TokenUser, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, GetDiskFreeSpaceExW, GetFileInformationByHandle,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::fs::{Access, FileId};
use crate::sddl;

/// `path` as a NUL-terminated UTF-16 string.
fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Copies a NUL-terminated UTF-16 string that Windows allocated, then frees it with `LocalFree`.
///
/// # Safety
/// `text` is null or a valid NUL-terminated string from `LocalAlloc`, not used afterwards.
unsafe fn take_local_string(text: *mut u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut len = 0;
    // SAFETY: the string is NUL-terminated (caller), so every offset up to the NUL is in bounds.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` elements were just read one by one.
    let copy = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    // SAFETY: allocated by LocalAlloc (caller); freed once.
    unsafe { LocalFree(text.cast()) };
    copy
}

/// The SID of the user this process runs as, e.g. `S-1-5-21-...-1001` or `S-1-5-19`.
pub(crate) fn current_user_sid() -> io::Result<String> {
    static SID: OnceLock<Result<String, i32>> = OnceLock::new();
    SID.get_or_init(|| user_sid().map_err(|e| e.raw_os_error().unwrap_or(0)))
        .clone()
        .map_err(io::Error::from_raw_os_error)
}

fn user_sid() -> io::Result<String> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo handle; `token` receives a handle we close below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = token_user_sid(token);
    // SAFETY: `token` was opened above and is closed exactly once.
    unsafe { CloseHandle(token) };
    result
}

fn token_user_sid(token: HANDLE) -> io::Result<String> {
    let mut needed = 0_u32;
    // SAFETY: a null buffer of length 0 only asks for the size.
    unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &raw mut needed) };
    // u64 elements: TOKEN_USER holds pointers, so the buffer must be pointer-aligned.
    let mut buffer = vec![0_u64; (needed as usize).div_ceil(8).max(1)];
    let size = u32::try_from(buffer.len() * 8).map_err(|_| io::ErrorKind::InvalidData)?;
    // SAFETY: `buffer` has `size` writable, aligned bytes.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size,
            &raw mut needed,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success the buffer starts with a TOKEN_USER whose SID points into the buffer,
    // which lives until the end of this function.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: `sid` is valid (above); `text` receives a LocalAlloc'd string.
    if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: allocated by ConvertSidToStringSidW, NUL-terminated, not used again.
    Ok(unsafe { take_local_string(text) })
}

/// The `S-1-...` form of an SDDL alias such as `LA` (machine-relative), or `None`.
fn alias_sid(alias: &str) -> Option<String> {
    let text = wide(OsStr::new(alias));
    let mut sid: PSID = ptr::null_mut();
    // SAFETY: `text` is NUL-terminated; `sid` receives a LocalAlloc'd SID.
    if unsafe { ConvertStringSidToSidW(text.as_ptr(), &raw mut sid) } == 0 {
        return None;
    }
    let mut out: *mut u16 = ptr::null_mut();
    // SAFETY: `sid` is valid until freed below; `out` receives a LocalAlloc'd string.
    let ok = unsafe { ConvertSidToStringSidW(sid, &raw mut out) };
    // SAFETY: allocated by ConvertStringSidToSidW; freed once.
    unsafe { LocalFree(sid.cast()) };
    // SAFETY: allocated by ConvertSidToStringSidW, NUL-terminated, not used again.
    (ok != 0).then(|| unsafe { take_local_string(out) })
}

/// Replaces the DACL of `path` with the one in `sddl_text`.
fn set_dacl(path: &Path, sddl_text: &str, protected: bool) -> io::Result<()> {
    let text = wide(OsStr::new(sddl_text));
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: `text` is NUL-terminated; `descriptor` receives a LocalAlloc'd descriptor.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &raw mut descriptor,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        let (mut present, mut defaulted) = (0, 0);
        let mut dacl: *mut ACL = ptr::null_mut();
        // SAFETY: `descriptor` is valid until it is freed below; `dacl` points into it.
        let ok = unsafe {
            GetSecurityDescriptorDacl(
                descriptor,
                &raw mut present,
                &raw mut dacl,
                &raw mut defaulted,
            )
        };
        if ok == 0 || present == 0 {
            return Err(io::Error::other("the SDDL text has no DACL"));
        }
        let info: OBJECT_SECURITY_INFORMATION = DACL_SECURITY_INFORMATION
            | if protected {
                PROTECTED_DACL_SECURITY_INFORMATION
            } else {
                UNPROTECTED_DACL_SECURITY_INFORMATION
            };
        let name = wide(path.as_os_str());
        // SAFETY: `name` is NUL-terminated; `dacl` is valid (above); owner, group and SACL are
        // not changed (null).
        let status = unsafe {
            SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                info,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null(),
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status.cast_signed()))
        }
    })();
    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW; freed once.
    unsafe { LocalFree(descriptor.cast()) };
    result
}

/// The DACL of `path` as SDDL text (`D:...`).
fn dacl_text(path: &Path) -> io::Result<String> {
    let name = wide(path.as_os_str());
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let mut dacl: *mut ACL = ptr::null_mut();
    // SAFETY: `name` is NUL-terminated; `descriptor` receives a LocalAlloc'd descriptor that
    // `dacl` points into.
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut dacl,
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status.cast_signed()));
    }
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: `descriptor` is valid; `text` receives a LocalAlloc'd string.
    let ok = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &raw mut text,
            ptr::null_mut(),
        )
    };
    let result = if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: allocated by the call above, NUL-terminated, not used again.
        Ok(unsafe { take_local_string(text) })
    };
    // SAFETY: allocated by GetNamedSecurityInfoW; freed once.
    unsafe { LocalFree(descriptor.cast()) };
    result
}

pub(crate) fn create_private_dir_all(path: &Path) -> io::Result<()> {
    let missing: Vec<&Path> = path
        .ancestors()
        .take_while(|p| !p.as_os_str().is_empty() && !p.exists())
        .collect();
    std::fs::create_dir_all(path)?;
    for dir in missing.into_iter().rev() {
        restrict(dir, true)?;
    }
    Ok(())
}

pub(crate) fn restrict(path: &Path, dir: bool) -> io::Result<()> {
    set_dacl(path, &sddl::private_dacl(&current_user_sid()?, dir), true)
}

pub(crate) fn open_private(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    let existed = path.exists();
    let file = options.open(path)?;
    if !existed {
        restrict(path, false)?;
    }
    Ok(file)
}

pub(crate) fn access(path: &Path) -> io::Result<Access> {
    let dacl = dacl_text(path)?;
    let others = sddl::others_with_access(&dacl, &current_user_sid()?, &alias_sid);
    Ok(Access {
        private: others.is_empty(),
        detail: if others.is_empty() {
            "owner-only ACL".to_owned()
        } else {
            format!("ACL also grants access to {}", others.join(", "))
        },
    })
}

pub(crate) fn others_can_write(path: &Path) -> io::Result<bool> {
    // An ACL does not say read from write in a way worth parsing here: any other entry counts.
    Ok(!access(path)?.private)
}

pub(crate) fn fix_command(path: &Path, dir: bool) -> String {
    let inherit = if dir { "(OI)(CI)" } else { "" };
    format!(
        "icacls \"{}\" /inheritance:r /grant:r \"%USERNAME%:{inherit}F\" \"SYSTEM:{inherit}F\" \
         \"Administrators:{inherit}F\"",
        path.display()
    )
}

pub(crate) fn no_follow(options: &mut OpenOptions) {
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
}

pub(crate) fn is_executable(meta: &std::fs::Metadata, path: &Path) -> bool {
    let runnable = ["exe", "com", "bat", "cmd"];
    meta.is_file()
        && path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| runnable.iter().any(|r| r.eq_ignore_ascii_case(e)))
}

pub(crate) fn file_id(path: &Path) -> io::Result<FileId> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is valid (plain integers).
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for this call; `info` is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(FileId {
        volume: u64::from(info.dwVolumeSerialNumber),
        index: (u128::from(info.nFileIndexHigh) << 32) | u128::from(info.nFileIndexLow),
    })
}

pub(crate) fn available_space(path: &Path) -> Option<u64> {
    let name = wide(path.as_os_str());
    let mut free = 0_u64;
    // SAFETY: `name` is NUL-terminated; the two totals are not asked for (null).
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &raw mut free,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

pub(crate) fn total_memory() -> Option<u64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).ok()?,
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: `status` is writable and its length field is set, as the call requires.
    (unsafe { GlobalMemoryStatusEx(&raw mut status) } != 0).then_some(status.ullTotalPhys)
}

#[cfg(any(test, feature = "test-util"))]
pub(crate) fn loosen(path: &Path) -> io::Result<()> {
    set_dacl(path, &sddl::loose_dacl(&current_user_sid()?), false)
}
