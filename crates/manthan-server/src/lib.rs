//! The `manthan-server` binary: serve, service (Windows), migrate, admin, flags, doctor.
//!
//! [`boot`] wires the real services together, [`serve`] runs the listeners, and [`commands`]
//! holds the other subcommands. `main.rs` only parses arguments and dispatches.

pub mod boot;
pub mod cli;
pub mod cluster;
pub mod commands;
pub mod docs_gen;
pub mod doctor;
pub mod models;
pub mod serve;
pub mod service;

use std::collections::BTreeMap;

use manthan_config::{CliOverrides, LoadOptions, Loaded, Secret};

use crate::boot::{Error, fail};

/// Loads the configuration with the process environment and the command-line values, and returns
/// it with the environment (the flags read `MANTHAN_FLAG_*` from it).
///
/// # Errors
/// Every problem of the configuration, one per line.
pub fn load(
    path: Option<std::path::PathBuf>,
    cli: CliOverrides,
) -> Result<(Loaded, BTreeMap<String, String>), Error> {
    let options = LoadOptions::from_process(path, cli);
    let env = options.env.clone();
    let loaded = manthan_config::load(&options).map_err(|e| fail(e.to_string()))?;
    Ok((loaded, env))
}

/// The command-line layer of the configuration.
#[must_use]
pub fn overrides(
    bind: Option<String>,
    public_url: Option<String>,
    database_url: Option<String>,
    log_format: Option<&str>,
) -> CliOverrides {
    CliOverrides {
        bind,
        public_url,
        database_url: database_url.map(Secret::new),
        log_format: log_format.map(str::to_owned),
    }
}
