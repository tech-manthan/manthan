//! Layered configuration: defaults → `manthan.toml` → `MANTHAN_*` env → CLI (ADR-0009).
//!
//! [`load`] merges and validates everything and returns a [`Loaded`]: the typed tree ([`Config`]),
//! the URLs derived from `exposure.public_url` ([`PublicUrls`]) and the data of `config show`.
//! The key reference is `docs/specs/config.md`.

pub mod duration;
mod flag_table;
mod load;
pub mod schema;
mod secret;
mod toml_tree;
mod urls;
mod validate;

pub use flag_table::{FlagTable, parse_flag_table};
pub use load::{
    CliOverrides, ConfigEntry, ConfigErrors, ConfigProblem, LoadOptions, Loaded, Source, load,
    parse_toml_value,
};
pub use schema::*;
pub use secret::Secret;
pub use urls::{BaseUrlPattern, PublicUrls};
pub use validate::{is_host_pattern, is_provider_slug, mailbox_address, parse_port_range};
