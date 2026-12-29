//! Output styles: text appended to the system prompt that changes how the agent answers.
//!
//! Files `output-styles/<name>.md` in `<project>/.manthan/`, `~/.manthan/` and enabled
//! plugins, with front matter `name` and `description`; the body is the instruction. Built in:
//! `default` (nothing added), `concise` and `explanatory`. The settings key `outputStyle` (or
//! `/output-style`) picks one.

use serde::{Deserialize, Serialize};

use crate::{ExtensionError, Loaded, Places, Source};

/// Output style front matter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct StyleFrontmatter {
    /// Name (default: the file name).
    #[serde(default)]
    pub name: Option<String>,
    /// One line for `/output-style`.
    #[serde(default)]
    pub description: Option<String>,
}

/// One output style.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputStyle {
    /// Name, as `outputStyle` names it (`<plugin>:<name>` for plugin styles).
    pub name: String,
    /// One line.
    pub description: String,
    /// Appended to the system prompt (empty for `default`).
    pub prompt: String,
    /// Where it came from.
    pub source: Source,
}

const CONCISE: &str = "# Output style: concise\n\nAnswer in as few words as the task allows. \
Lead with the result; skip preambles, summaries of what you are about to do and restating the \
question. Use short sentences and lists. Show code only where it changes something, and do not \
explain routine steps unless asked.";

const EXPLANATORY: &str = "# Output style: explanatory\n\nWhile you work, explain the why: \
before a change, say briefly what you will do and why that approach; after it, point out the \
design choices, the trade-offs and anything the user may want to learn from the code base. \
Keep explanations next to the work they explain, and keep them short and concrete.";

/// The built-in styles.
#[must_use]
pub fn builtin() -> Vec<OutputStyle> {
    let style = |name: &str, description: &str, prompt: &str| OutputStyle {
        name: name.to_owned(),
        description: description.to_owned(),
        prompt: prompt.to_owned(),
        source: Source::Builtin,
    };
    vec![
        style("default", "the agent's usual answers", ""),
        style("concise", "short answers, results first", CONCISE),
        style(
            "explanatory",
            "explains choices and trade-offs while working",
            EXPLANATORY,
        ),
    ]
}

/// Every style: built in, project, user, plugins (the first of a name wins, so the built-in
/// names cannot be replaced).
#[must_use]
pub fn discover(places: &Places) -> Loaded<OutputStyle> {
    let mut out = Loaded {
        items: builtin(),
        errors: Vec::new(),
    };
    let mut dirs = places.own("output-styles");
    for plugin in &places.plugins {
        for dir in plugin.dirs("output-styles", &plugin.manifest.output_styles) {
            dirs.push((
                dir,
                Source::Plugin {
                    id: plugin.id.clone(),
                },
            ));
        }
    }
    for (dir, source) in dirs {
        for path in crate::sorted_entries(&dir, &mut out.errors) {
            if path.extension().is_none_or(|e| e != "md") || !path.is_file() {
                continue;
            }
            match crate::read_text(&path).and_then(|text| parse(&text, &path, source.clone())) {
                Ok(style) => {
                    if !out.items.iter().any(|s| s.name == style.name) {
                        out.items.push(style);
                    }
                }
                Err(e) => out.errors.push(e),
            }
        }
    }
    out
}

fn parse(
    text: &str,
    path: &std::path::Path,
    source: Source,
) -> Result<OutputStyle, ExtensionError> {
    let invalid = |message: String| ExtensionError::Invalid {
        path: path.to_owned(),
        message,
    };
    let (meta, body): (StyleFrontmatter, _) = crate::frontmatter::parse(text).map_err(&invalid)?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| invalid("file name is not UTF-8".to_owned()))?;
    let name = meta.name.unwrap_or_else(|| stem.to_owned());
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(invalid(format!(
            "style name {name:?}: use letters, digits, '-' and '_'"
        )));
    }
    if body.trim().is_empty() {
        return Err(invalid(
            "the style's instructions (body) are empty".to_owned(),
        ));
    }
    let name = match &source {
        Source::Plugin { id } => format!("{}:{name}", id.split('@').next().unwrap_or(id)),
        _ => name,
    };
    Ok(OutputStyle {
        name,
        description: meta.description.unwrap_or_default(),
        prompt: body.trim().to_owned(),
        source,
    })
}

/// The style called `name` (case-insensitive).
#[must_use]
pub fn find<'a>(styles: &'a [OutputStyle], name: &str) -> Option<&'a OutputStyle> {
    styles
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name.trim()))
}
