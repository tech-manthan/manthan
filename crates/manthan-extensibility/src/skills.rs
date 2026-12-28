//! Skills: folders with a `SKILL.md`.
//!
//! Places: `<project>/.manthan/skills/<name>/SKILL.md`, `~/.manthan/skills/<name>/SKILL.md`,
//! and `skills/<name>/SKILL.md` inside enabled plugins. The front matter's `name` and
//! `description` are listed in the prompt; the body (and any files next to it, which the body
//! may name) loads only when the model calls the skill tool.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{ExtensionError, Source};

/// `SKILL.md` front matter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct SkillFrontmatter {
    /// Lower-case letters, digits and `-`, at most 64 characters; equals the folder name.
    pub name: String,
    /// What it does and when to use it (this is what the model sees until it loads the skill).
    pub description: String,
    /// Tools the skill may use without asking while it is active (rule syntax).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    /// Licence of the skill's files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Free-form data for tools that manage skills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
}

/// A loaded skill (body not read yet).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    /// Front matter.
    pub meta: SkillFrontmatter,
    /// The skill folder.
    pub dir: PathBuf,
    /// Where it came from.
    pub source: Source,
}

impl Skill {
    /// Parses `SKILL.md` text from `dir`.
    pub fn parse(text: &str, dir: PathBuf, source: Source) -> Result<Self, ExtensionError> {
        let invalid = |message: String| ExtensionError::Invalid {
            path: dir.join("SKILL.md"),
            message,
        };
        let (meta, _body): (SkillFrontmatter, _) =
            crate::frontmatter::parse(text).map_err(&invalid)?;
        if !valid_name(&meta.name) {
            return Err(invalid(format!(
                "name {:?}: lower-case letters, digits and '-', at most 64",
                meta.name
            )));
        }
        if dir.file_name().and_then(|n| n.to_str()) != Some(meta.name.as_str()) {
            return Err(invalid(format!(
                "name {:?} must equal the folder name",
                meta.name
            )));
        }
        if meta.description.trim().is_empty() {
            return Err(invalid("description is empty".to_owned()));
        }
        Ok(Self { meta, dir, source })
    }

    /// The listed name: `<plugin>:<name>` for plugin skills.
    #[must_use]
    pub fn qualified_name(&self) -> String {
        match &self.source {
            Source::Plugin { id } => {
                let plugin = id.split('@').next().unwrap_or(id);
                format!("{plugin}:{}", self.meta.name)
            }
            _ => self.meta.name.clone(),
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}
