//! Custom agents for the subagent tool: `.manthan/agents/<name>.md` (project),
//! `~/.manthan/agents/<name>.md` (user), `agents/<name>.md` in plugins. The body is the agent's
//! system prompt.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{ExtensionError, Source};

/// Agent front matter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct AgentFrontmatter {
    /// Lower-case letters, digits and `-`.
    pub name: String,
    /// When the main agent should hand work to it (the subagent tool lists this).
    pub description: String,
    /// Tools it may use, comma-separated or a list (`None`: every tool of the parent except the
    /// subagent tool itself).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolList>,
    /// `inherit` (default) or `<provider>/<model>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Display colour in the terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// `tools:` as `"read, grep"` or `[read, grep]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolList {
    /// Comma-separated.
    Text(String),
    /// A list.
    List(Vec<String>),
}

impl ToolList {
    /// The names, trimmed, without empties.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        match self {
            Self::Text(t) => t
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            Self::List(l) => l
                .iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }
}

/// A loaded agent definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDefinition {
    /// Front matter.
    pub meta: AgentFrontmatter,
    /// System prompt.
    pub prompt: String,
    /// The file.
    pub path: PathBuf,
    /// Where it came from.
    pub source: Source,
}

impl AgentDefinition {
    /// Parses an agent file.
    pub fn parse(text: &str, path: PathBuf, source: Source) -> Result<Self, ExtensionError> {
        let invalid = |message: String| ExtensionError::Invalid {
            path: path.clone(),
            message,
        };
        let (meta, body): (AgentFrontmatter, _) =
            crate::frontmatter::parse(text).map_err(&invalid)?;
        if meta.name.is_empty()
            || !meta
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(invalid(format!(
                "name {:?}: lower-case letters, digits and '-'",
                meta.name
            )));
        }
        if body.trim().is_empty() {
            return Err(invalid("the system prompt (body) is empty".to_owned()));
        }
        Ok(Self {
            meta,
            prompt: body.trim().to_owned(),
            path,
            source,
        })
    }
}
