//! Owner-only named pipes: a security descriptor built from SDDL text (`crate::sddl`) handed to
//! tokio's `CreateNamedPipeW`, and the DACL of a pipe read back from its handle.

#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::ptr;

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
};

use super::{alias_sid, current_user_sid, take_local_string, wide};
use crate::sddl;

/// Creates an instance of the pipe at `path` (`\\.\pipe\<name>`) that only the current user can
/// open, for local clients only, in byte mode, read and write. With `first`, creating fails
/// (`PermissionDenied`) when any process already has a pipe of that name; later instances of
/// the server's own pipe pass `first = false`.
///
/// Must be called inside a tokio runtime with I/O enabled.
pub fn create_private_pipe(path: &str, first: bool) -> io::Result<NamedPipeServer> {
    let text = wide(OsStr::new(&sddl::user_only_dacl(&current_user_sid()?)));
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
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>())
            .map_err(|_| io::ErrorKind::InvalidData)?,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true)
        .access_inbound(true)
        .access_outbound(true);
    // SAFETY: `attributes` is a valid SECURITY_ATTRIBUTES whose descriptor lives until it is
    // freed below, after the call has copied it into the new pipe.
    let created =
        unsafe { options.create_with_security_attributes_raw(path, (&raw mut attributes).cast()) };
    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW; freed once.
    unsafe { LocalFree(descriptor.cast()) };
    created
}

/// The SIDs that the DACL of the pipe (or other kernel object) behind `handle` grants access
/// to, in `S-1-...` form. An error when the DACL is missing (everyone has access) or cannot be
/// read.
pub fn granted_sids(handle: &impl AsRawHandle) -> io::Result<Vec<String>> {
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let mut dacl: *mut ACL = ptr::null_mut();
    // SAFETY: the handle is open while `handle` is borrowed; `descriptor` receives a
    // LocalAlloc'd descriptor that `dacl` points into; owner, group and SACL are not asked for.
    let status = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_KERNEL_OBJECT,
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
    // SAFETY: allocated by GetSecurityInfo; freed once.
    unsafe { LocalFree(descriptor.cast()) };
    let dacl_text = result?;
    sddl::granted_sids(&dacl_text, &alias_sid).ok_or_else(|| {
        io::Error::other(format!(
            "the pipe's DACL is missing or unreadable: {dacl_text}"
        ))
    })
}
