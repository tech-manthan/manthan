//! Skills: folders with a `SKILL.md`.
//!
//! Places: `<project>/.manthan/skills/<name>/SKILL.md`, `~/.manthan/skills/<name>/SKILL.md`,
//! and `skills/<name>/SKILL.md` inside enabled plugins. The front matter's `name` and
//! `description` are listed in the prompt; the body (and any files next to it, which the body
//! may name) loads only when the model calls the skill tool.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{ExtensionError, Loaded, Places, Source};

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

    /// The body of `SKILL.md` (instructions), read now.
    pub fn load_body(&self) -> Result<String, ExtensionError> {
        let path = self.dir.join("SKILL.md");
        let text = crate::read_text(&path)?;
        let (_, body) =
            crate::frontmatter::split(&text).map_err(|message| ExtensionError::Invalid {
                path: path.clone(),
                message,
            })?;
        Ok(body.trim().to_owned())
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

/// Finds every skill: project, then user (a user skill with a project skill's name is
/// hidden), then enabled plugins (as `<plugin>:<name>`).
#[must_use]
pub fn discover(places: &Places) -> Loaded<Skill> {
    let mut out = Loaded::default();
    let mut dirs = places.own("skills");
    for plugin in &places.plugins {
        for dir in plugin.dirs("skills", &plugin.manifest.skills) {
            dirs.push((
                dir,
                Source::Plugin {
                    id: plugin.id.clone(),
                },
            ));
        }
    }
    for (root, source) in dirs {
        for dir in crate::sorted_entries(&root, &mut out.errors) {
            let file = dir.join("SKILL.md");
            if !file.is_file() {
                continue;
            }
            let skill = crate::read_text(&file)
                .and_then(|text| Skill::parse(&text, dir.clone(), source.clone()));
            match skill {
                Ok(skill) => {
                    let name = skill.qualified_name();
                    if !out.items.iter().any(|s: &Skill| s.qualified_name() == name) {
                        out.items.push(skill);
                    }
                }
                Err(e) => out.errors.push(e),
            }
        }
    }
    out
}

/// The skills section of the system prompt: at most `max_listed` lines `- <name>: <description>`
/// with descriptions cut to `max_description_chars`. Empty when there are none.
#[must_use]
pub fn listing(skills: &[Skill], max_listed: u32, max_description_chars: u32) -> String {
    use std::fmt::Write as _;
    if skills.is_empty() {
        return String::new();
    }
    let max_listed = usize::try_from(max_listed).unwrap_or(usize::MAX);
    let max_chars = usize::try_from(max_description_chars).unwrap_or(usize::MAX);
    let mut out = String::from(
        "# Skills\n\nSkills are folders of instructions and scripts for particular tasks. When a \
         task matches a skill's description, call the `skill` tool with its name first; it \
         returns the instructions and the folder they refer to.\n",
    );
    for skill in skills.iter().take(max_listed) {
        let description: String = skill
            .meta
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut cut: String = description.chars().take(max_chars).collect();
        if description.chars().count() > max_chars {
            cut.push('…');
        }
        let _ = write!(out, "\n- {}: {cut}", skill.qualified_name());
    }
    if skills.len() > max_listed {
        let _ = write!(
            out,
            "\n\n({} more skills are not listed; the `skill` tool finds them by name.)",
            skills.len() - max_listed
        );
    }
    out
}
