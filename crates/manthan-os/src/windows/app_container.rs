//! AppContainer runs (see `crate::app_container`): profile, ACL grants, restricted token,
//! security capabilities, Job Object.
#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::io;
use std::os::windows::io::{FromRawHandle as _, OwnedHandle, RawHandle};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_SUCCESS, GENERIC_EXECUTE, GENERIC_READ, GENERIC_WRITE, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
    NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID,
    TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    ACL, CreateRestrictedToken, DACL_SECURITY_INFORMATION, DISABLE_MAX_PRIVILEGE, FreeSid,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::DELETE;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    OpenProcessToken, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION,
    ResumeThread, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::job::Job;
use super::wide;
use crate::app_container::{AppContainerRun, command_line};

/// `HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)`.
const ALREADY_EXISTS: i32 = 0x8007_00B7_u32.cast_signed();
/// `SE_GROUP_ENABLED`.
const GROUP_ENABLED: u32 = 4;
/// Capability SIDs: `internetClient`, `privateNetworkClientServer`.
const NETWORK_CAPABILITIES: [&str; 2] = ["S-1-15-3-1", "S-1-15-3-3"];

/// A SID that Windows allocated, freed on drop with the function that matches.
struct Sid {
    sid: PSID,
    local: bool,
}

impl Drop for Sid {
    fn drop(&mut self) {
        if self.sid.is_null() {
            return;
        }
        if self.local {
            // SAFETY: allocated by ConvertStringSidToSidW (LocalAlloc); freed once.
            unsafe { LocalFree(self.sid.cast()) };
        } else {
            // SAFETY: allocated by the AppContainer functions, which document FreeSid.
            unsafe { FreeSid(self.sid) };
        }
    }
}

fn hresult(hr: i32, what: &str) -> io::Error {
    io::Error::other(format!(
        "{what} failed (HRESULT {:#010x})",
        hr.cast_unsigned()
    ))
}

/// The container's SID, creating its profile the first time.
fn container_sid(name: &str) -> io::Result<Sid> {
    let wname = wide(OsStr::new(name));
    let mut sid: PSID = ptr::null_mut();
    // SAFETY: the strings are NUL-terminated; no capabilities (null, 0); `sid` receives a SID.
    let hr = unsafe {
        CreateAppContainerProfile(
            wname.as_ptr(),
            wname.as_ptr(),
            wname.as_ptr(),
            ptr::null(),
            0,
            &raw mut sid,
        )
    };
    if hr == ALREADY_EXISTS {
        // SAFETY: `wname` is NUL-terminated; `sid` receives a SID.
        let hr = unsafe { DeriveAppContainerSidFromAppContainerName(wname.as_ptr(), &raw mut sid) };
        if hr < 0 {
            return Err(hresult(hr, "DeriveAppContainerSidFromAppContainerName"));
        }
    } else if hr < 0 {
        return Err(hresult(hr, "CreateAppContainerProfile"));
    }
    Ok(Sid { sid, local: false })
}

fn string_sid(text: &str) -> io::Result<Sid> {
    let w = wide(OsStr::new(text));
    let mut sid: PSID = ptr::null_mut();
    // SAFETY: `w` is NUL-terminated; `sid` receives a LocalAlloc'd SID.
    if unsafe { ConvertStringSidToSidW(w.as_ptr(), &raw mut sid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Sid { sid, local: true })
}

/// Adds an inheritable allow entry for `sid` to the DACL of `path`.
fn grant(path: &std::path::Path, sid: &Sid, write: bool) -> io::Result<()> {
    let name = wide(path.as_os_str());
    let mut dacl: *mut ACL = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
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
    let mut rights = GENERIC_READ | GENERIC_EXECUTE;
    if write {
        rights |= GENERIC_WRITE | DELETE;
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: sid.sid.cast(),
        },
    };
    let mut new_dacl: *mut ACL = ptr::null_mut();
    // SAFETY: one valid entry; `dacl` stays valid while `descriptor` lives; `new_dacl`
    // receives a LocalAlloc'd ACL.
    let status = unsafe { SetEntriesInAclW(1, &raw const entry, dacl, &raw mut new_dacl) };
    // SAFETY: allocated by GetNamedSecurityInfoW; `dacl` is not used after this.
    unsafe { LocalFree(descriptor.cast()) };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status.cast_signed()));
    }
    // SAFETY: `name` is NUL-terminated; `new_dacl` is a valid ACL.
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            new_dacl,
            ptr::null(),
        )
    };
    // SAFETY: allocated by SetEntriesInAclW; freed once.
    unsafe { LocalFree(new_dacl.cast()) };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status.cast_signed()));
    }
    Ok(())
}

/// A primary token like ours, without privileges.
fn restricted_token() -> io::Result<OwnedHandle> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: pseudo handle of this process; `token` receives a handle we own.
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT,
            &raw mut token,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh handle nothing else owns.
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    let mut restricted: HANDLE = ptr::null_mut();
    // SAFETY: `token` is open; no SIDs or privileges listed; `restricted` receives a handle.
    let ok = unsafe {
        CreateRestrictedToken(
            std::os::windows::io::AsRawHandle::as_raw_handle(&token),
            DISABLE_MAX_PRIVILEGE,
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            &raw mut restricted,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh handle nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(restricted as RawHandle) })
}

/// A process attribute list holding one security-capabilities entry.
struct Attributes {
    buffer: Vec<u8>,
}

impl Attributes {
    fn new(caps: &SECURITY_CAPABILITIES) -> io::Result<Self> {
        let mut size = 0usize;
        // SAFETY: a size query with a null list is documented to fail with the needed size.
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &raw mut size) };
        let mut buffer = vec![0u8; size];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = buffer.as_mut_ptr().cast();
        // SAFETY: `buffer` has the size Windows asked for.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &raw mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let attrs = Self { buffer };
        // SAFETY: the list is initialised; `caps` outlives the process creation (the caller
        // keeps it until CreateProcessAsUserW returns).
        let ok = unsafe {
            UpdateProcThreadAttribute(
                attrs.list(),
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                (&raw const *caps).cast(),
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(attrs)
    }

    fn list(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_ptr().cast_mut().cast()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`; deleted once.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// Runs `run` (see `crate::app_container::run`).
pub(crate) fn run(run: &AppContainerRun) -> io::Result<i32> {
    let container = container_sid(&run.name)?;
    for (path, write) in &run.grants {
        if path.exists() {
            grant(path, &container, *write)?;
        }
    }
    let cap_sids: Vec<Sid> = if run.network {
        NETWORK_CAPABILITIES
            .iter()
            .map(|s| string_sid(s))
            .collect::<io::Result<_>>()?
    } else {
        Vec::new()
    };
    let mut caps: Vec<SID_AND_ATTRIBUTES> = cap_sids
        .iter()
        .map(|s| SID_AND_ATTRIBUTES {
            Sid: s.sid,
            Attributes: GROUP_ENABLED,
        })
        .collect();
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: container.sid,
        Capabilities: if caps.is_empty() {
            ptr::null_mut()
        } else {
            caps.as_mut_ptr()
        },
        CapabilityCount: u32::try_from(caps.len()).map_err(|_| io::ErrorKind::InvalidInput)?,
        Reserved: 0,
    };
    let attrs = Attributes::new(&security)?;
    let token = restricted_token()?;
    let mut line = wide(OsStr::new(&command_line(&run.program, &run.args)));
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = u32::try_from(std::mem::size_of::<STARTUPINFOEXW>())
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    startup.lpAttributeList = attrs.list();
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: the token is open; `line` is a writable NUL-terminated buffer; the standard
    // handles are inherited (bInheritHandles = 1); the environment and directory are this
    // process's (null); `startup` and the attribute list stay alive for the call.
    let ok = unsafe {
        CreateProcessAsUserW(
            std::os::windows::io::AsRawHandle::as_raw_handle(&token),
            ptr::null(),
            line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            ptr::null(),
            ptr::null(),
            (&raw const startup).cast(),
            &raw mut info,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both handles were just returned to us and nothing else owns them.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess as RawHandle) };
    // SAFETY: as above.
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread as RawHandle) };
    let job = Job::new()?;
    job.assign(std::os::windows::io::AsRawHandle::as_raw_handle(&process))?;
    // SAFETY: the thread handle is open; the process was created suspended.
    unsafe { ResumeThread(std::os::windows::io::AsRawHandle::as_raw_handle(&thread)) };
    // SAFETY: the process handle is open.
    unsafe {
        WaitForSingleObject(
            std::os::windows::io::AsRawHandle::as_raw_handle(&process),
            INFINITE,
        )
    };
    let mut code = 1u32;
    // SAFETY: the process handle is open; `code` receives the exit code.
    unsafe {
        GetExitCodeProcess(
            std::os::windows::io::AsRawHandle::as_raw_handle(&process),
            &raw mut code,
        )
    };
    drop(job);
    Ok(code.cast_signed())
}
