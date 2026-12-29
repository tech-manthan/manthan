//! PDF through pdfium, loaded at run time from `media.pdfium_library`, the Manthan home's
//! `lib/pdfium/`, or the system library folders. Per page: its text; pages with pictures or
//! with almost no text (scans, drawings) are also rendered as images, within the image budget.
//!
//! pdfium can be bound once per process, so the first library found stays in use.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use image::{DynamicImage, RgbaImage};
use pdfium_render::prelude::*;

use crate::{Converted, MediaError, MediaKind, Part, Range, images};

/// Pages with fewer characters of text than this are rendered (a scan or a drawing).
const MIN_TEXT_CHARS: usize = 16;

/// The bound library, kept for the life of the process.
static PDFIUM: Mutex<Option<Pdfium>> = Mutex::new(None);

/// Where pdfium is looked for, in order: `configured`, then `<home>/lib/pdfium/`, then the
/// system library folders (`None` stands for those).
#[must_use]
pub fn candidates(configured: Option<&Path>, home: Option<&Path>) -> Vec<Option<PathBuf>> {
    let mut out = Vec::new();
    if let Some(path) = configured {
        out.push(Some(if path.is_dir() {
            Pdfium::pdfium_platform_library_name_at_path(path)
        } else {
            path.to_owned()
        }));
    }
    if let Some(home) = home {
        out.push(Some(Pdfium::pdfium_platform_library_name_at_path(
            &home.join("lib").join("pdfium"),
        )));
    }
    out.push(None);
    out
}

/// The message when no pdfium library was found.
#[must_use]
pub fn missing_message(tried: &[Option<PathBuf>]) -> String {
    let paths: Vec<String> = tried
        .iter()
        .map(|p| {
            p.as_ref().map_or_else(
                || "the system library folders".to_owned(),
                |p| p.display().to_string(),
            )
        })
        .collect();
    format!(
        "reading PDFs needs the pdfium library, which was not found (looked in: {}). Install it \
         as the Manthan docs describe (Media input: installing pdfium) or set media.pdfium_library",
        paths.join(", ")
    )
}

fn with_pdfium<T>(
    candidates: &[Option<PathBuf>],
    f: impl FnOnce(&Pdfium) -> Result<T, MediaError>,
) -> Result<T, MediaError> {
    let mut slot = PDFIUM.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_none() {
        for candidate in candidates {
            let bound = match candidate {
                Some(path) if path.is_file() => Pdfium::bind_to_library(path),
                Some(_) => continue,
                None => Pdfium::bind_to_system_library(),
            };
            if let Ok(bindings) = bound {
                *slot = Some(Pdfium::new(bindings));
                break;
            }
        }
    }
    match slot.as_ref() {
        Some(pdfium) => f(pdfium),
        None => Err(MediaError::MissingTool(missing_message(candidates))),
    }
}

/// Whether a pdfium library can be bound (for `/doctor`).
#[must_use]
pub fn available(candidates: &[Option<PathBuf>]) -> bool {
    with_pdfium(candidates, |_| Ok(())).is_ok()
}

fn render(page: &PdfPage<'_>, max_side: u32) -> Result<DynamicImage, MediaError> {
    let (w, h) = (page.width().value, page.height().value);
    let longest = w.max(h).max(1.0);
    #[allow(clippy::cast_precision_loss)] // pixel sizes are small
    let scale = max_side as f32 / longest;
    #[allow(clippy::cast_possible_truncation)] // bounded by max_side
    let (tw, th) = (
        (w * scale).round().max(1.0) as i32,
        (h * scale).round().max(1.0) as i32,
    );
    let config = PdfRenderConfig::new()
        .set_target_width(tw)
        .set_maximum_height(th.max(1));
    let bitmap = page
        .render_with_config(&config)
        .map_err(|e| MediaError::Invalid(format!("rendering a page: {e}")))?;
    let (bw, bh) = (
        u32::try_from(bitmap.width()).unwrap_or(0),
        u32::try_from(bitmap.height()).unwrap_or(0),
    );
    let rgba = RgbaImage::from_raw(bw, bh, bitmap.as_rgba_bytes())
        .ok_or_else(|| MediaError::Invalid("a page rendered to an unexpected size".to_owned()))?;
    Ok(DynamicImage::ImageRgba8(rgba))
}

/// Converts a PDF: pages `range.pages` (default the first `default_pages`).
///
/// # Errors
/// `MissingTool` without pdfium; `Invalid` for a damaged or password-protected file.
pub fn pdf(
    bytes: Vec<u8>,
    candidates: &[Option<PathBuf>],
    range: &Range,
    default_pages: u32,
    max_side: u32,
    max_images: u32,
    vision: bool,
) -> Result<Converted, MediaError> {
    with_pdfium(candidates, |pdfium| {
        let doc = pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|e| match e {
                PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
                    MediaError::Invalid("the PDF is password protected".to_owned())
                }
                e => MediaError::Invalid(format!("not a readable PDF: {e}")),
            })?;
        let total = u32::try_from(doc.pages().len()).unwrap_or(0);
        let (first, last) = match range.pages {
            Some((a, b)) => (a.max(1), b.max(a.max(1)).min(total)),
            None => (1, default_pages.max(1).min(total)),
        };
        let mut out = format!("PDF with {total} page(s).\n\n");
        if first > total {
            let _ = writeln!(out, "(no page {first}; it has {total})");
        }
        let mut parts = Vec::new();
        let mut budget = max_images;
        let mut not_rendered = Vec::new();
        for n in first..=last {
            let Ok(index) = i32::try_from(n - 1) else {
                break;
            };
            let page = doc
                .pages()
                .get(index)
                .map_err(|e| MediaError::Invalid(format!("page {n}: {e}")))?;
            let text = page.text().map(|t| t.all()).unwrap_or_default();
            let text = text.trim();
            let has_picture = page
                .objects()
                .iter()
                .any(|o| o.object_type() == PdfPageObjectType::Image);
            let _ = writeln!(out, "## Page {n}\n");
            if !text.is_empty() {
                let _ = writeln!(out, "{text}\n");
            }
            let wants_image = has_picture || text.chars().count() < MIN_TEXT_CHARS;
            if wants_image && vision {
                if budget == 0 {
                    not_rendered.push(n);
                    let _ = writeln!(
                        out,
                        "[Page {n} has pictures or no text; its image was not included]\n"
                    );
                    continue;
                }
                let label = format!("page {n}");
                let prepared = images::fit(&render(&page, max_side)?, max_side, has_picture)?;
                budget -= 1;
                parts.push(prepared.into_part(label.clone()));
                let _ = writeln!(out, "[Image: {label}]\n");
            } else if text.is_empty() {
                let _ = writeln!(
                    out,
                    "(no text on this page; it is probably a scan or a drawing)\n"
                );
            }
        }
        let mut omitted = Vec::new();
        if last < total && first <= total {
            omitted.push(format!(
                "pages {}–{total} (read with pages \"{}-{}\")",
                last + 1,
                last + 1,
                (last + 1 + (last - first)).min(total)
            ));
        }
        if first > 1 && first <= total {
            omitted.push(format!("pages 1–{}", first - 1));
        }
        if !not_rendered.is_empty() {
            let pages: Vec<String> = not_rendered.iter().map(u32::to_string).collect();
            omitted.push(format!(
                "page images of {} (the image limit was reached; read those pages alone to see them)",
                pages.join(", ")
            ));
        }
        let mut all = vec![Part::Text {
            text: out.trim_end().to_owned(),
        }];
        all.extend(parts);
        Ok(Converted {
            kind: MediaKind::Pdf,
            parts: all,
            omitted: (!omitted.is_empty()).then(|| omitted.join("; ")),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_go_config_home_system() {
        let c = candidates(Some(Path::new("/x/libpdfium.so")), Some(Path::new("/h")));
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].as_deref(), Some(Path::new("/x/libpdfium.so")));
        assert!(c[1].as_ref().unwrap().starts_with("/h/lib/pdfium"));
        assert!(c[2].is_none());
        let msg = missing_message(&c);
        assert!(
            msg.contains("/x/libpdfium.so") && msg.contains("media.pdfium_library"),
            "{msg}"
        );
    }
}
