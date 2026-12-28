//! The sandbox escape suite: what a sandboxed command must not get away with, per OS, plus the
//! work it must still be able to do. Runs on macOS locally and in CI, on Linux in CI (and in a
//! local Linux container), on Windows in CI. With `MANTHAN_SANDBOX_REQUIRE=1` (set in CI) a
//! mechanism that is unavailable fails the run instead of being skipped.

mod support;

#[cfg(unix)]
mod common_cases;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
