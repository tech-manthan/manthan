//! File kind from magic bytes, then extension.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The kinds the pipeline knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MediaKind {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// GIF.
    Gif,
    /// WebP.
    Webp,
    /// PDF.
    Pdf,
    /// Word.
    Docx,
    /// PowerPoint.
    Pptx,
    /// Excel.
    Xlsx,
    /// CSV or TSV.
    Csv,
    /// Jupyter notebook.
    Notebook,
    /// Audio (mp3, wav, m4a, ogg, flac).
    Audio,
    /// Video (mp4, mov, webm, mkv).
    Video,
    /// Anything else (read as text by the `read` tool).
    Other,
}

impl MediaKind {
    /// `true` for image kinds.
    #[must_use]
    pub const fn is_image(self) -> bool {
        matches!(self, Self::Png | Self::Jpeg | Self::Gif | Self::Webp)
    }
}

/// The kind of a file from its first bytes (at least 16 when the file has them) and its name.
/// Magic bytes win; zip-based Office files and text formats go by extension.
#[must_use]
pub fn detect(path: &Path, head: &[u8]) -> MediaKind {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return MediaKind::Png;
    }
    if head.starts_with(&[0xff, 0xd8, 0xff]) {
        return MediaKind::Jpeg;
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return MediaKind::Gif;
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return MediaKind::Webp;
    }
    if head.starts_with(b"%PDF-") {
        return MediaKind::Pdf;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "docx" => MediaKind::Docx,
        "pptx" => MediaKind::Pptx,
        "xlsx" | "xlsm" | "xls" | "ods" => MediaKind::Xlsx,
        "csv" | "tsv" => MediaKind::Csv,
        "ipynb" => MediaKind::Notebook,
        "mp3" | "wav" | "m4a" | "ogg" | "flac" => MediaKind::Audio,
        "mp4" | "mov" | "webm" | "mkv" => MediaKind::Video,
        _ => MediaKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_bytes_win_over_extensions() {
        assert_eq!(
            detect(Path::new("a.txt"), b"\x89PNG\r\n\x1a\n...."),
            MediaKind::Png
        );
        assert_eq!(detect(Path::new("x"), b"%PDF-1.7"), MediaKind::Pdf);
        assert_eq!(
            detect(Path::new("x"), b"RIFF\0\0\0\0WEBPVP8 "),
            MediaKind::Webp
        );
        assert_eq!(
            detect(Path::new("Deck.PPTX"), b"PK\x03\x04"),
            MediaKind::Pptx
        );
        assert_eq!(detect(Path::new("n.ipynb"), b"{"), MediaKind::Notebook);
        assert_eq!(detect(Path::new("main.rs"), b"fn main"), MediaKind::Other);
        assert!(MediaKind::Gif.is_image() && !MediaKind::Pdf.is_image());
    }
}
