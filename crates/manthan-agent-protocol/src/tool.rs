//! Tool vocabulary shared by tools, permissions, providers and core.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What the model sees of a tool: name, description and the JSON Schema of its input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolSpec {
    /// Unique tool name, e.g. `read`, `bash`. Permission rules use it (`Bash(...)` matches
    /// case-insensitively, docs/specs/agent-interfaces.md § Rule syntax).
    pub name: String,
    /// Written for the model: when to use the tool and how its errors read.
    pub description: String,
    /// JSON Schema (draft 2020-12 subset all providers accept) of the input object.
    pub input_schema: serde_json::Value,
}

/// The kind of effect a tool has. Decides parallelism (only `read` runs in parallel) and the
/// permission default per mode (§11.1, §11.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Reads files or state, changes nothing (read, glob, grep).
    Read,
    /// Changes files (write, edit).
    Edit,
    /// Runs commands (bash).
    Execute,
    /// Reaches the network (web_fetch).
    Network,
    /// Changes only agent state (todo); never asks.
    Internal,
}

/// Read or write access to a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PathAccess {
    /// Read the path (or list/search a directory).
    Read,
    /// Create, change or delete the path.
    Write,
}

/// What a tool call touches, which permission rules match against. Computed by the tool from
/// its input before it runs ([`ToolSpec`] alone is not enough: `bash` targets a command).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PermissionTarget {
    /// Touches nothing outside agent state (todo).
    None,
    /// One or more paths, absolute and normalised (no `..`, symlinks not resolved).
    Paths {
        /// The paths.
        paths: Vec<PathBuf>,
        /// Read or write.
        access: PathAccess,
    },
    /// A shell command line, checked sub-command by sub-command.
    Command {
        /// The full command line as the model sent it.
        command: String,
        /// Directory it starts in (absolute).
        cwd: PathBuf,
    },
    /// A URL; rules match on its host (`WebFetch(domain:x)`).
    Url {
        /// The URL as the model sent it.
        url: String,
    },
}
