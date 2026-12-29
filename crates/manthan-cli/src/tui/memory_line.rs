//! `#` in the input (`ui.memory_shortcut`): `# always run the tests with --locked` adds the
//! text as a list item to the project memory file (`AGENTS.md` at the project root, the file
//! `/memory` opens), instead of sending it to the model.

use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Longest line taken.
pub const MAX_CHARS: usize = 2000;

/// The text of a `#` line: `Some` for `# text` (one `#`, then the text), `None` for anything
/// else (a `##` heading, `#` alone, `#123` without a space is still a note).
pub fn note(input: &str) -> Option<&str> {
    let rest = input.strip_prefix('#')?;
    if rest.starts_with('#') {
        return None;
    }
    let text = rest.trim();
    (!text.is_empty()).then_some(text)
}

/// Appends `text` as `- text` to the memory file under `root`, creating it when missing;
/// returns the file.
///
/// # Errors
/// The text is too long or spans lines, or the file cannot be written.
pub fn append(root: &Path, text: &str) -> Result<PathBuf, String> {
    if text.chars().count() > MAX_CHARS {
        return Err(format!(
            "a memory line is at most {MAX_CHARS} characters; use /memory for longer notes"
        ));
    }
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let path = super::panels::memory_file(root)?;
    let existing = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = String::new();
    if !existing.is_empty() && !existing.ends_with(b"\n") {
        out.push('\n');
    }
    out.push_str("- ");
    out.push_str(&line);
    out.push('\n');
    file.write_all(out.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_lines_are_notes() {
        assert_eq!(note("# use pnpm"), Some("use pnpm"));
        assert_eq!(note("#use pnpm  "), Some("use pnpm"));
        assert_eq!(note("## heading"), None);
        assert_eq!(note("#"), None);
        assert_eq!(note("#   "), None);
        assert_eq!(note("not # a note"), None);
    }

    #[test]
    fn appends_a_list_item() {
        let root = std::env::temp_dir().join(format!(
            "manthan-memory-line-{}-{}",
            std::process::id(),
            crate::files::now_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = append(&root, "run   tests\nwith --locked").unwrap();
        assert_eq!(path, root.join("AGENTS.md"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Project instructions"), "{text}");
        assert!(text.ends_with("\n- run tests with --locked\n"), "{text}");
        // A file without a final new line gets one first.
        std::fs::write(&path, "# Notes").unwrap();
        append(&root, "second").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# Notes\n- second\n"
        );
        assert!(append(&root, &"x".repeat(MAX_CHARS + 1)).is_err());
        // A file that cannot be written is an error, not a panic.
        let missing = root.join("no/such/dir");
        assert!(append(&missing, "x").is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
