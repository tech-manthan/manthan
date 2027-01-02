//! `manthan`: the coding agent's command-line client.
//!
//! A thin client over `manthan-agent-core`: it loads `~/.manthan/config.toml`, builds the
//! providers, tools, permission engine and stores, and then either runs the interactive TUI
//! ([`tui`]), one non-interactive task ([`exec`]), or talks to Manthan Server for the device
//! login ([`login`]).
//!
//! Contract: `docs/specs/agent-interfaces.md` § CLI.

pub mod acp;
pub mod app_server;
pub mod approval;
pub mod auth_hint;
pub mod cli;
pub mod commands;
pub mod config;
pub mod credentials;
pub mod error;
pub mod exec;
pub mod extensions;
mod files;
pub mod flags;
pub mod login;
pub mod mcp_serve;
pub mod plugins;
pub mod policy;
pub mod project;
pub mod runtime;
pub mod server;
pub mod sessions;
pub mod trust;
pub mod tui;
pub mod web_search;

pub use error::CliError;
