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

use crate::{ExtensionError, Loaded, Places, Source};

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

    /// The name typed after `/`: `<plugin>:<name>` for plugin commands.
    #[must_use]
    pub fn qualified_name(&self) -> String {
        match &self.source {
            Source::Plugin { id } => {
                let plugin = id.split('@').next().unwrap_or(id);
                format!("{plugin}:{}", self.name)
            }
            _ => self.name.clone(),
        }
    }

    /// Menu text: the description, else the body's first non-empty line.
    #[must_use]
    pub fn about(&self) -> String {
        self.meta.description.clone().unwrap_or_else(|| {
            self.body
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .chars()
                .take(80)
                .collect()
        })
    }

    /// The prompt with `$ARGUMENTS` and `$1`…`$9` filled in. A body without `$ARGUMENTS`
    /// gets the arguments appended, so they are never lost. `@path` and `` !`cmd` `` are left
    /// for core, which checks permissions.
    #[must_use]
    pub fn expand(&self, arguments: &str) -> String {
        let arguments = arguments.trim();
        let words: Vec<&str> = arguments.split_whitespace().collect();
        let uses_arguments = self.body.contains("$ARGUMENTS");
        let uses_words = (1..=9).any(|i| self.body.contains(&format!("${i}")));
        let mut out = self.body.replace("$ARGUMENTS", arguments);
        for i in (1..=9).rev() {
            let value = words.get(i - 1).copied().unwrap_or("");
            out = out.replace(&format!("${i}"), value);
        }
        if !uses_arguments && !uses_words && !arguments.is_empty() {
            out = out.trim_end().to_owned();
            out.push_str("\n\nARGUMENTS: ");
            out.push_str(arguments);
        }
        out
    }
}

/// The `` !`cmd` `` lines of an expanded prompt: `(line index, command)`.
#[must_use]
pub fn shell_lines(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let line = line.trim();
            let cmd = line.strip_prefix("!`")?.strip_suffix('`')?;
            (!cmd.trim().is_empty() && !cmd.contains('`')).then(|| (i, cmd.trim().to_owned()))
        })
        .collect()
}

/// `text` with the given lines replaced (by index).
#[must_use]
pub fn replace_lines(text: &str, replacements: &[(usize, String)]) -> String {
    text.lines()
        .enumerate()
        .map(|(i, line)| {
            replacements
                .iter()
                .find(|(j, _)| *j == i)
                .map_or(line, |(_, r)| r.as_str())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A piece of an expanded prompt: text, or an `@path` mention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// Text as written.
    Text(String),
    /// `@path` (without the `@`), at the start or after white space; trailing punctuation is
    /// not part of it.
    Mention(String),
}

/// Splits `text` at `@path` mentions. An `@` inside a word (`a@b.org`) is text.
#[must_use]
pub fn segments(text: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut chars = text.char_indices().peekable();
    let mut prev_ws = true;
    while let Some((i, c)) = chars.next() {
        if c == '@' && prev_ws {
            let rest = &text[i + 1..];
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let word = rest[..end].trim_end_matches(['.', ',', ';', ':', ')', '!', '?', '"', '\'']);
            if !word.is_empty() {
                if !buf.is_empty() {
                    out.push(Segment::Text(std::mem::take(&mut buf)));
                }
                out.push(Segment::Mention(word.to_owned()));
                // Skip the mention's characters; keep any trailing punctuation as text.
                let skip_to = i + 1 + word.len();
                while chars.peek().is_some_and(|(j, _)| *j < skip_to) {
                    chars.next();
                }
                prev_ws = false;
                continue;
            }
        }
        prev_ws = c.is_whitespace();
        buf.push(c);
    }
    if !buf.is_empty() {
        out.push(Segment::Text(buf));
    }
    out
}

/// Finds every command: project, then user (hidden by a project command of the same name),
/// then enabled plugins (as `<plugin>:<name>`). Files are `**/*.md` below each `commands`
/// folder; subfolders become the namespace.
#[must_use]
pub fn discover(places: &Places) -> Loaded<SlashCommand> {
    let mut out = Loaded::default();
    let mut dirs = places.own("commands");
    for plugin in &places.plugins {
        for dir in plugin.dirs("commands", &plugin.manifest.commands) {
            dirs.push((
                dir,
                Source::Plugin {
                    id: plugin.id.clone(),
                },
            ));
        }
    }
    for (root, source) in dirs {
        let mut files = Vec::new();
        walk_md(&root, &root, 0, &mut files, &mut out.errors);
        for (rel, path) in files {
            let cmd = crate::read_text(&path)
                .and_then(|text| SlashCommand::parse(&text, &rel, path.clone(), source.clone()));
            match cmd {
                Ok(cmd) => {
                    if !valid_command_name(&cmd.name) {
                        out.errors.push(ExtensionError::Invalid {
                            path,
                            message: format!(
                                "command name {:?}: use letters, digits, '-' and '_'",
                                cmd.name
                            ),
                        });
                        continue;
                    }
                    let name = cmd.qualified_name();
                    if !out
                        .items
                        .iter()
                        .any(|c: &SlashCommand| c.qualified_name() == name)
                    {
                        out.items.push(cmd);
                    }
                }
                Err(e) => out.errors.push(e),
            }
        }
    }
    out
}

fn valid_command_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Most folder levels below `commands/` searched.
const MAX_DEPTH: usize = 4;

/// `*.md` files below `dir`, as (path relative to `root`, path), sorted; symlinked folders
/// are not followed.
fn walk_md(
    root: &std::path::Path,
    dir: &std::path::Path,
    depth: usize,
    out: &mut Vec<(PathBuf, PathBuf)>,
    errors: &mut Vec<ExtensionError>,
) {
    for path in crate::sorted_entries(dir, errors) {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth < MAX_DEPTH {
                walk_md(root, &path, depth + 1, out, errors);
            }
        } else if path.extension().is_some_and(|e| e == "md")
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push((rel.to_path_buf(), path.clone()));
        }
    }
}
