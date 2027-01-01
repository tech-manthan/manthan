//! OS glue for Manthan, so the other crates have no `cfg(unix)`/`cfg(windows)` of their own for
//! these concerns:
//!
//! - [`fs`]: owner-only files and directories (Unix modes, Windows DACLs), free disk space, file
//!   identity, executables, opening without following links;
//! - [`process`]: child processes in their own process group that die with the server (Windows
//!   Job Objects);
//! - [`sys`]: machine facts (physical memory);
//! - [`app_container`]: Windows AppContainer runs for the agent's sandbox;
//! - [`pipe`]: Windows named pipes only the current user can open.
//!
//! Unsafe code is allowed only in the private `windows` module (Win32 calls through
//! `windows-sys`); see README.md and ADR-0017.

pub mod app_container;
pub mod fs;
pub mod pipe;
pub mod process;
pub mod sys;

mod sddl;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as imp;
#[cfg(windows)]
use windows as imp;
