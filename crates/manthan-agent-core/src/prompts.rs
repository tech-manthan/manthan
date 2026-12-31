//! The system prompt, the compaction prompt and the tool descriptions, from the versioned
//! files in `prompts/` (tuned against the evals, not edited ad hoc).
//!
//! A new version goes in a new `prompts/v<N>/` directory and [`VERSION`] moves to it, so eval
//! baselines name the prompt version they ran with. Nothing here names a model, and nothing
//! volatile (dates, counters) goes into the system prompt: it is the start of the stable
//! prefix that prompt caches reuse.

use std::path::Path;

/// The prompt version in use (directory under `prompts/`).
pub const VERSION: &str = "v2";

const SYSTEM: &str = include_str!("../prompts/v2/system.md");
const COMPACT: &str = include_str!("../prompts/v2/compact.md");

/// Tool descriptions by tool name. A tool without a file keeps its own description.
const TOOLS: &[(&str, &str)] = &[
    ("read", include_str!("../prompts/v2/tools/read.md")),
    ("write", include_str!("../prompts/v2/tools/write.md")),
    ("edit", include_str!("../prompts/v2/tools/edit.md")),
    ("glob", include_str!("../prompts/v2/tools/glob.md")),
    ("grep", include_str!("../prompts/v2/tools/grep.md")),
    ("bash", include_str!("../prompts/v2/tools/bash.md")),
    (
        "web_fetch",
        include_str!("../prompts/v2/tools/web_fetch.md"),
    ),
    ("todo", include_str!("../prompts/v2/tools/todo.md")),
];

/// The system prompt for a thread. Depends only on values fixed for the thread's life.
pub fn system(cwd: &Path, project_root: &Path) -> String {
    SYSTEM
        .replace("{{cwd}}", &cwd.display().to_string())
        .replace("{{project_root}}", &project_root.display().to_string())
        .replace("{{platform}}", std::env::consts::OS)
        .trim_end()
        .to_owned()
}

/// Instructions for the compaction summary.
pub fn compact() -> &'static str {
    COMPACT.trim_end()
}

/// The description sent to the model for tool `name`, if `prompts/` has one.
pub fn tool_description(name: &str) -> Option<&'static str> {
    TOOLS
        .iter()
        .find(|(tool, _)| *tool == name)
        .map(|(_, text)| text.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_fill_every_placeholder_and_have_every_builtin_tool() {
        let prompt = system(Path::new("/work/demo/src"), Path::new("/work/demo"));
        assert!(!prompt.contains("{{"), "{prompt}");
        assert!(prompt.contains("Working directory: /work/demo/src"));
        assert!(prompt.contains("Project root: /work/demo"));
        assert_eq!(
            prompt,
            system(Path::new("/work/demo/src"), Path::new("/work/demo"))
        );
        for name in [
            "read",
            "write",
            "edit",
            "glob",
            "grep",
            "bash",
            "web_fetch",
            "todo",
        ] {
            let text = tool_description(name).unwrap();
            assert!(!text.is_empty() && !text.ends_with('\n'), "{name}");
        }
        assert!(tool_description("nope").is_none());
        assert!(compact().contains("## Files changed"));
    }

    /// The built-in tools carry the same descriptions, so a tool used without this crate's
    /// prompts (or a new switch such as media input) tells the model the same thing.
    #[test]
    fn tool_descriptions_match_the_builtin_tools() {
        let tools =
            manthan_tools::builtin(std::sync::Arc::new(manthan_tools::ToolsConfig::default()));
        let mut checked = 0;
        for tool in tools {
            let spec = tool.spec();
            if let Some(text) = tool_description(&spec.name) {
                assert_eq!(text, spec.description, "{}", spec.name);
                checked += 1;
            }
        }
        assert_eq!(checked, TOOLS.len());
    }
}
