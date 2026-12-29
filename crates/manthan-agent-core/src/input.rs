//! User input: the text the model sees, and `@path` mentions attached as file contents.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use manthan_agent_protocol::{ImagePart, PathAccess, PermissionTarget, ToolKind, UserContent};
use manthan_permissions::{PermissionDecision, PermissionEngine, PermissionRequest};
use manthan_tools::media::{MediaFailure, MediaHook, MediaRange};
use tokio::io::AsyncReadExt as _;
use tokio_util::sync::CancellationToken;

/// Most directory entries listed for a mentioned directory.
const MAX_LISTING: usize = 200;

/// The text of a message: text parts as typed, mentions as `@path`.
pub(crate) fn text_of(content: &[UserContent]) -> String {
    let mut out = String::new();
    for part in content {
        match part {
            UserContent::Text { text } => out.push_str(text),
            UserContent::Mention { path } => {
                if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                    out.push(' ');
                }
                out.push('@');
                out.push_str(&path.display().to_string());
            }
            _ => {}
        }
    }
    out
}

/// A short title from the first message.
pub(crate) fn title_of(content: &[UserContent]) -> Option<String> {
    let text = text_of(content);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut title: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        title.push('…');
    }
    Some(title)
}

fn absolute(cwd: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_owned()
    } else {
        cwd.join(path)
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The attachments for every mention in `content`. Each is checked like a `read` of that
/// path: a denied path (a secret, say) is not attached; anything else is, since the user
/// named it. Files are cut at `max_bytes`.
pub(crate) async fn expand_mentions(
    content: &[UserContent],
    cwd: &Path,
    project_root: &Path,
    permissions: &dyn PermissionEngine,
    max_bytes: u64,
    media: Option<&dyn MediaHook>,
    images: &mut Vec<ImagePart>,
) -> Vec<String> {
    let mut out = Vec::new();
    for part in content {
        let UserContent::Mention { path } = part else {
            continue;
        };
        let path = absolute(cwd, path);
        let request = PermissionRequest {
            tool: "read".to_owned(),
            kind: ToolKind::Read,
            target: PermissionTarget::Paths {
                paths: vec![path.clone()],
                access: PathAccess::Read,
            },
            input: serde_json::json!({ "path": path }),
            project_root: project_root.to_owned(),
        };
        let shown = path.display();
        if let PermissionDecision::Deny(reason) = permissions.check(&request) {
            out.push(format!(
                "<mention path=\"{shown}\">Not attached: {}</mention>",
                reason.message
            ));
            continue;
        }
        if let Some(media) = media
            && let Some(text) = media_mention(&path, media, images).await
        {
            out.push(text);
            continue;
        }
        out.push(read_mention(&path, max_bytes).await);
    }
    out
}

/// Whether the user may read `path`, as a `read` of it would be checked.
pub(crate) fn may_read(
    path: &Path,
    project_root: &Path,
    permissions: &dyn PermissionEngine,
) -> Result<(), String> {
    let request = PermissionRequest {
        tool: "read".to_owned(),
        kind: ToolKind::Read,
        target: PermissionTarget::Paths {
            paths: vec![path.to_owned()],
            access: PathAccess::Read,
        },
        input: serde_json::json!({ "path": path }),
        project_root: project_root.to_owned(),
    };
    match permissions.check(&request) {
        PermissionDecision::Deny(reason) => Err(reason.message),
        _ => Ok(()),
    }
}

/// A mentioned media file converted; `None` when it is not one.
async fn media_mention(
    path: &Path,
    media: &dyn MediaHook,
    images: &mut Vec<ImagePart>,
) -> Option<String> {
    let mut head = Vec::new();
    let file = tokio::fs::File::open(path).await.ok()?;
    if !tokio::fs::metadata(path).await.ok()?.is_file() {
        return None;
    }
    file.take(64).read_to_end(&mut head).await.ok()?;
    if !media.converts(path, &head, false) {
        return None;
    }
    let shown = path.display();
    Some(
        match media
            .convert_file(path, MediaRange::default(), CancellationToken::new())
            .await
        {
            Ok(out) => {
                images.extend(out.images);
                let note = out
                    .omitted
                    .map(|o| format!("\n[Not included: {o}]"))
                    .unwrap_or_default();
                format!(
                    "<file path=\"{shown}\">\n{}{note}\n</file>",
                    out.text.trim_end()
                )
            }
            Err(MediaFailure::Cancelled) => {
                format!("<mention path=\"{shown}\">Not attached: cancelled</mention>")
            }
            Err(MediaFailure::Message(m)) => {
                format!("<mention path=\"{shown}\">Not attached: {m}</mention>")
            }
        },
    )
}

async fn read_mention(path: &Path, max_bytes: u64) -> String {
    let shown = path.display();
    let meta = match tokio::fs::metadata(path).await {
        Ok(meta) => meta,
        Err(e) => return format!("<mention path=\"{shown}\">Not attached: {e}</mention>"),
    };
    if meta.is_dir() {
        let mut names = Vec::new();
        if let Ok(mut dir) = tokio::fs::read_dir(path).await {
            while let Ok(Some(entry)) = dir.next_entry().await {
                let mut name = entry.file_name().to_string_lossy().into_owned();
                if entry.file_type().await.is_ok_and(|t| t.is_dir()) {
                    name.push('/');
                }
                names.push(name);
            }
        }
        names.sort();
        let more = names.len().saturating_sub(MAX_LISTING);
        names.truncate(MAX_LISTING);
        let mut listing = names.join("\n");
        if more > 0 {
            let _ = write!(listing, "\n... and {more} more");
        }
        return format!("<directory path=\"{shown}\">\n{listing}\n</directory>");
    }
    // Only regular files: a device (`/dev/zero`) or a FIFO would never end or never start.
    if !meta.is_file() {
        return format!("<mention path=\"{shown}\">Not attached: not a regular file</mention>");
    }
    // At most `max_bytes` (plus one, to tell a cut) are read, however large the file.
    let mut bytes = Vec::new();
    let read = match tokio::fs::File::open(path).await {
        Ok(file) => file
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .await
            .map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = read {
        return format!("<mention path=\"{shown}\">Not attached: {e}</mention>");
    }
    let limit = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let cut = bytes.len() > limit;
    let slice = &bytes[..bytes.len().min(limit)];
    let text = match std::str::from_utf8(slice) {
        Ok(text) if !text.contains('\0') => text.to_owned(),
        // A cut in the middle of a character: drop the partial one.
        Err(e) if cut && slice.len() - e.valid_up_to() < 4 => {
            String::from_utf8_lossy(&slice[..e.valid_up_to()]).into_owned()
        }
        _ => return format!("<mention path=\"{shown}\">Not attached: not a text file</mention>"),
    };
    let note = if cut {
        format!("\n[cut at {max_bytes} bytes; read the file for the rest]")
    } else {
        String::new()
    };
    format!("<file path=\"{shown}\">\n{text}{note}\n</file>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_title() {
        let content = vec![
            UserContent::Text {
                text: "look at".to_owned(),
            },
            UserContent::Mention {
                path: "src/main.rs".into(),
            },
        ];
        assert_eq!(text_of(&content), "look at @src/main.rs");
        assert_eq!(title_of(&content).as_deref(), Some("look at @src/main.rs"));
        assert_eq!(
            absolute(Path::new("/w/a"), Path::new("../b/./c")),
            PathBuf::from("/w/b/c")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn special_files_are_not_read() {
        // `/dev/zero` never ends: reading it whole would never return.
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            read_mention(Path::new("/dev/zero"), 1024),
        )
        .await
        .expect("reading a mention of /dev/zero did not return");
        assert!(out.contains("Not attached"), "{out}");
    }

    #[tokio::test]
    async fn large_files_are_cut_without_reading_them_whole() {
        let dir = std::env::temp_dir().join(format!(
            "manthan-mention-{}",
            manthan_agent_protocol::ThreadId::new_v7()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("big.txt");
        std::fs::write(&file, "a".repeat(10_000)).unwrap();
        let out = read_mention(&file, 100).await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            out.contains(&"a".repeat(100)) && !out.contains(&"a".repeat(101)),
            "{out}"
        );
        assert!(out.contains("[cut at 100 bytes"), "{out}");
    }
}
