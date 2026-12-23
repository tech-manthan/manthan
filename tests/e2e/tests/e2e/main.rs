//! End-to-end suite (1.J): the real server with MockBackend, over HTTP.
//!
//! Threat-model tests here carry `Threat: T-…` in their doc comment
//! (`docs/specs/threat-model.md`).

mod admin_authz;
mod device;
mod flags;
mod keys;
mod limits;
mod sessions;
mod signup;
mod threat_catalogue;
