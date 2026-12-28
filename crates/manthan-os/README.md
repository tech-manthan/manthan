# manthan-os

OS glue: owner-only files and directories (Unix modes, Windows DACLs), free disk space, file
identity, child-process containment (Windows Job Objects) and machine facts. The other crates
call this instead of carrying their own `cfg(unix)`/`cfg(windows)` code for these concerns.

## Unsafe code

The workspace forbids `unsafe`. This crate only denies it, and allows it in one place:
`src/windows/` (Win32 calls through `windows-sys`: security descriptors, `GetDiskFreeSpaceExW`,
`GetFileInformationByHandle`, `GlobalMemoryStatusEx`, Job Objects, `GenerateConsoleCtrlEvent`, and for the agent sandbox AppContainer profiles, ACL grants, restricted tokens and `CreateProcessAsUserW`).
Each block is a single call with a `// SAFETY:` comment. The SDDL text those calls exchange is
built and parsed in `src/sddl.rs` without unsafe code, and tested on every OS. Unix code uses
`rustix` and std, no unsafe. Decision record: `docs/adr/0017-os-portability.md`.

What runs only on Windows CI (it cannot run on the Mac or in the Linux container): the
`fs` tests against real DACLs, `process` Job Object tests, and `sys::total_memory`.
