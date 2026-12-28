//! Custom slash commands: Markdown files under `.manthan/commands/`.
//!
//! `<project>/.manthan/commands/review.md` is `/review`; a subfolder adds a namespace shown in
//! the menu (`frontend/build.md` is `/build`, "(project:frontend)"). User commands live in
//! `~/.manthan/commands/`; a project command wins over a user command of the same name, and
//! built-in commands win over both. The body is the prompt; `$ARGUMENTS` is replaced by
//! everything after the command, `$1`…`$9` by single words, `@path` attaches a file, and a line
//! `` !`cmd` `` runs `cmd` (after a permission check) and puts its output there.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{ExtensionError, Source};

/// Command front matter (all optional).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct CommandFrontmatter {
    /// Menu text (default: the body's first line).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Shown after the name in the menu, e.g. `<file> [--fix]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    /// Tools allowed without asking while the command's turn runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    /// Model for the turn, `<provider>/<model>`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The model may not run this command by itself through the skill tool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_model_invocation: Option<bool>,
}

/// A loaded command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    /// Name without `/`.
    pub name: String,
    /// Subfolder namespace, if any.
    pub namespace: Option<String>,
    /// Front matter.
    pub meta: CommandFrontmatter,
    /// The prompt template.
    pub body: String,
    /// The file.
    pub path: PathBuf,
    /// Where it came from.
    pub source: Source,
}

impl SlashCommand {
    /// Parses a command file. `rel` is its path below the `commands` folder.
    pub fn parse(
        text: &str,
        rel: &std::path::Path,
        path: PathBuf,
        source: Source,
    ) -> Result<Self, ExtensionError> {
        let invalid = |message: String| ExtensionError::Invalid {
            path: path.clone(),
            message,
        };
        let (meta, body): (CommandFrontmatter, _) =
            crate::frontmatter::parse(text).map_err(&invalid)?;
        let name = rel
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("file name is not UTF-8".to_owned()))?
            .to_owned();
        let namespace = rel
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, ":"));
        Ok(Self {
            name,
            namespace,
            meta,
            body: body.to_owned(),
            path,
            source,
        })
    }

    /// The prompt with `$ARGUMENTS` and `$1`…`$9` filled in. `@path` and `` !`cmd` `` are left
    /// for core, which checks permissions.
    #[must_use]
    pub fn expand(&self, arguments: &str) -> String {
        let words: Vec<&str> = arguments.split_whitespace().collect();
        let mut out = self.body.replace("$ARGUMENTS", arguments.trim());
        for i in (1..=9).rev() {
            let value = words.get(i - 1).copied().unwrap_or("");
            out = out.replace(&format!("${i}"), value);
        }
        out
    }
}
