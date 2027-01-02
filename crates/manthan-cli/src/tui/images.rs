//! Images and files put into the input (`ui.paste_images`): a pasted or dragged-in image path
//! becomes an image chip (`[image 1: shot.png]`) and goes to the model as an image; another
//! dragged-in file becomes an `@` mention; Ctrl+V reads an image from the system clipboard
//! (macOS `osascript`, Wayland `wl-paste`, X11 `xclip`).
//!
//! A terminal hands a drag-in to the program as typed text: the paths, quoted or with `\`
//! before spaces, sometimes as `file://` URLs. A paste counts as a drag-in only when every
//! word of it names an existing file.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Image file extensions the model can take.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

/// Largest clipboard image taken.
pub const MAX_CLIPBOARD_BYTES: usize = 20 * 1024 * 1024;

/// A file named by a drag-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dropped {
    /// An image (sent as an image part).
    Image(PathBuf),
    /// Any other file (sent as an `@` mention).
    File(PathBuf),
}

/// The MIME type of an image path, by extension.
pub fn image_type(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    Some(match ext.as_str() {
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "image/jpeg",
    })
}

/// The files a paste names, when it is a drag-in: every word an existing file (relative words
/// against `cwd`). `None` for ordinary text.
pub fn dropped_files(text: &str, cwd: &Path) -> Option<Vec<Dropped>> {
    let words = split_paths(text.trim())?;
    if words.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for w in words {
        let w = w.strip_prefix("file://").map_or(w.clone(), percent_decode);
        let path = PathBuf::from(&w);
        let full = if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(&path)
        };
        if !full.is_file() {
            return None;
        }
        out.push(if image_type(&full).is_some() {
            Dropped::Image(full)
        } else {
            Dropped::File(full)
        });
    }
    Some(out)
}

/// Splits a drag-in into its paths: words separated by spaces or new lines, `'…'` and `"…"`
/// quoting, `\` escaping (not on Windows, where `\` separates the folders of a path and
/// terminals quote a path with spaces instead). `None` when a quote is not closed.
fn split_paths(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (None, '\\') if !cfg!(windows) => word.push(chars.next()?),
            (None, c) if c.is_whitespace() => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            (_, c) => word.push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    if !word.is_empty() {
        out.push(word);
    }
    Some(out)
}

/// `%20` and the like decoded (a `file://` URL); invalid escapes are kept as they are.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(ABC[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What `osascript -e 'the clipboard as «class PNGf»'` prints: `«data PNGf89504E…»`.
pub fn parse_osascript_png(text: &str) -> Option<Vec<u8>> {
    let hex = text.trim().strip_prefix("«data PNGf")?.strip_suffix('»')?;
    if hex.len() % 2 != 0 || hex.len() / 2 > MAX_CLIPBOARD_BYTES {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Whether `bytes` start like a PNG file.
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Reads a PNG image from the system clipboard, off the input loop.
///
/// # Errors
/// No clipboard program, no image on the clipboard, or one too large.
pub async fn clipboard_png() -> Result<Vec<u8>, String> {
    let attempts: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("osascript", &["-e", "the clipboard as «class PNGf»"])]
    } else if cfg!(windows) {
        return Err("pasting images from the clipboard is not supported on Windows yet; drag the file in instead".into());
    } else {
        &[
            ("wl-paste", &["--no-newline", "--type", "image/png"]),
            (
                "xclip",
                &["-selection", "clipboard", "-t", "image/png", "-o"],
            ),
        ]
    };
    let mut last = String::from("no clipboard program found");
    for (program, args) in attempts {
        let run = tokio::process::Command::new(program)
            .args(*args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = match tokio::time::timeout(Duration::from_secs(5), run).await {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => {
                last = format!("{program}: {e}");
                continue;
            }
            Err(_) => {
                last = format!("{program} did not answer");
                continue;
            }
        };
        if !output.status.success() {
            "the clipboard holds no image".clone_into(&mut last);
            continue;
        }
        let bytes = if *program == "osascript" {
            parse_osascript_png(&String::from_utf8_lossy(&output.stdout))
                .ok_or_else(|| "the clipboard holds no image".to_owned())?
        } else {
            output.stdout
        };
        if bytes.len() > MAX_CLIPBOARD_BYTES {
            return Err("the clipboard image is larger than 20 MB".into());
        }
        if !is_png(&bytes) {
            return Err("the clipboard holds no image".into());
        }
        return Ok(bytes);
    }
    Err(last)
}

/// The chip label for image number `n` (from 1) named `name`.
pub fn chip(n: usize, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("[image {n}: {name}]"),
        None => format!("[image {n}]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0xfd, 0x00]), "//79AA==");
    }

    #[test]
    fn osascript_output() {
        assert_eq!(
            parse_osascript_png("«data PNGf89504E470D0A1A0A»\n"),
            Some(b"\x89PNG\r\n\x1a\n".to_vec())
        );
        assert!(is_png(b"\x89PNG\r\n\x1a\nrest"));
        assert!(!is_png(b"GIF89a"));
        for bad in ["", "«data TIFF00»", "«data PNGf0»", "«data PNGfZZ»"] {
            assert_eq!(parse_osascript_png(bad), None, "{bad}");
        }
    }

    #[test]
    fn drag_ins_name_existing_files() {
        let dir = std::env::temp_dir().join(format!(
            "manthan-images-{}-{}",
            std::process::id(),
            crate::files::now_ms()
        ));
        std::fs::create_dir_all(dir.join("with space")).unwrap();
        let shot = dir.join("with space/Shot 1.PNG");
        let notes = dir.join("notes.md");
        std::fs::write(&shot, b"x").unwrap();
        std::fs::write(&notes, b"x").unwrap();
        let quoted = format!("'{}' {}", shot.display(), notes.display());
        assert_eq!(
            dropped_files(&quoted, &dir),
            Some(vec![
                Dropped::Image(shot.clone()),
                Dropped::File(notes.clone())
            ])
        );
        // Unix terminals escape spaces; on Windows `\\` is the path separator.
        if cfg!(unix) {
            let escaped = shot.display().to_string().replace(' ', "\\ ");
            assert_eq!(
                dropped_files(&escaped, &dir),
                Some(vec![Dropped::Image(shot.clone())])
            );
        }
        let url = format!("file://{}", shot.display().to_string().replace(' ', "%20"));
        assert_eq!(
            dropped_files(&url, &dir),
            Some(vec![Dropped::Image(shot.clone())])
        );
        assert_eq!(
            dropped_files("notes.md", &dir),
            Some(vec![Dropped::File(notes)])
        );
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("%é%41"), "%éA");
        // Ordinary text is not a drag-in.
        for text in [
            "fix the bug",
            "",
            "notes.md missing.md",
            "'unclosed",
            "with space",
        ] {
            assert_eq!(dropped_files(text, &dir), None, "{text}");
        }
        assert_eq!(image_type(&shot), Some("image/png"));
        assert_eq!(image_type(Path::new("a.jpeg")), Some("image/jpeg"));
        assert_eq!(image_type(Path::new("a.svg")), None);
        assert_eq!(chip(2, Some("a.png")), "[image 2: a.png]");
        assert_eq!(chip(1, None), "[image 1]");
        let _ = std::fs::remove_dir_all(dir);
    }
}
