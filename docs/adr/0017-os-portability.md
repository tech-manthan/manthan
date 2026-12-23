# ADR-0017: OS portability through one glue crate, `manthan-os`

- **Status:** Accepted
- **Date:** 2026-12-23
- **Deciders:** project owner (decision 2026-12-23: deploy on any OS), coordinator

## Context

Manthan Server was written on macOS and used `std::os::unix` directly in six crates: file modes
for private files (GAP-17), `statvfs`, device/inode numbers, process groups, signals and the
Unix-socket listener. The deployment laptop may run Linux or Windows, and CI runs all three.
Windows has none of these: privacy needs ACLs, children need a Job Object to die with the server,
and the Win32 calls involved are `unsafe` (the workspace forbids `unsafe`).

## Decision

- A leaf crate **`manthan-os`** owns the per-OS code: `fs` (create/restrict/check private files
  and directories, free space, file identity, no-follow opens, executables), `process` (own
  process group, containment, stop) and `sys` (physical memory). Other crates call it and keep
  no `cfg(unix)` of their own for these concerns (tests may still check exact Unix modes).
- **Private on Windows** = a protected DACL with full control for the current user, SYSTEM and
  Administrators (the analogue of root reading a 0700 directory); directories pass it on to new
  entries. The check accepts only those three (plus inherit-only CREATOR OWNER). The SDDL text is
  built and parsed in safe Rust and tested on every OS.
- **Children** start in their own process group (`setpgid` / `CREATE_NEW_PROCESS_GROUP`). On
  Windows each sidecar is in a Job Object with `KILL_ON_JOB_CLOSE`, so it dies even if the server
  is killed; stopping sends CTRL_BREAK and terminates the job after 2 s. Unix behaviour is
  unchanged (SIGKILL; pid records and `reap_orphans` for a killed server).
- **Unsafe code**: `manthan-os` sets `unsafe_code = "deny"` instead of the workspace's `forbid`
  and allows it only in `src/windows/` (README.md lists it), through `windows-sys` (MIT/Apache-2.0,
  the version tokio already uses). Each block is one Win32 call with a `// SAFETY:` comment. No
  maintained safe wrapper covers DACLs, so a wrapper crate would not remove the unsafe code.
- **Windows service**: `manthan-server service run` uses `windows-service` (MIT/Apache-2.0); its
  `define_windows_service!` expands unsafe code inside the dependency's macro, which the `forbid`
  lint in `manthan-server` does not flag.
- `server.bind = "unix:<path>"` is a config error where there are no Unix sockets.

## Consequences

- One place to review for OS behaviour and for `unsafe`; the DAG gains a leaf below every crate
  that touches files or processes.
- Windows-only tests (real DACLs, Job Objects, the service CLI) run only in CI on
  `windows-latest`, not on the Mac.
- Hard links on Windows are verified by volume serial and file index, so the catalog's
  `hard_link` option works there too.

## Alternatives considered

- **`cfg` blocks in each crate:** what we had; every crate would need its own unsafe Windows code.
- **`icacls` subprocesses instead of Win32 calls:** no unsafe, but slow, racy (output parsing,
  locale) and unusable for checks in `doctor` and tests.
- **WinSW or Task Scheduler only:** no graceful stop; kept as `install.ps1 -Mode Task`.
