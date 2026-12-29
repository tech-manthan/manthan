//! Word (`.docx`) and PowerPoint (`.pptx`) files: their XML parts read from the zip in
//! reading order. Headings, list items and tables become Markdown; embedded pictures become
//! image parts (resized), up to the image budget.
//!
//! Every zip entry is read with a size cap, so a small archive that inflates to gigabytes (a
//! zip bomb) is refused.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Cursor, Read as _};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

use crate::{Converted, MediaError, MediaKind, Part, Range, images};

/// Largest uncompressed XML part read.
const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;
/// Largest uncompressed embedded picture read.
const MAX_PICTURE_BYTES: u64 = 32 * 1024 * 1024;
/// Most entries in an archive.
const MAX_ENTRIES: usize = 20_000;

type Zip = ZipArchive<Cursor<Vec<u8>>>;

fn open(bytes: Vec<u8>) -> Result<Zip, MediaError> {
    let zip = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| MediaError::Invalid(format!("not a valid Office file: {e}")))?;
    if zip.len() > MAX_ENTRIES {
        return Err(MediaError::Invalid(format!(
            "the archive has {} entries (at most {MAX_ENTRIES} are read)",
            zip.len()
        )));
    }
    Ok(zip)
}

/// Reads entry `name`, at most `cap` bytes; `None` when there is no such entry.
fn entry(zip: &mut Zip, name: &str, cap: u64) -> Result<Option<Vec<u8>>, MediaError> {
    let Ok(file) = zip.by_name(name) else {
        return Ok(None);
    };
    let mut out = Vec::new();
    file.take(cap + 1)
        .read_to_end(&mut out)
        .map_err(|e| MediaError::Invalid(format!("{name}: {e}")))?;
    if out.len() as u64 > cap {
        return Err(MediaError::Invalid(format!(
            "{name} inflates to more than {cap} bytes"
        )));
    }
    Ok(Some(out))
}

fn attr(e: &BytesStart<'_>, local: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find_map(|a| (a.key.local_name().as_ref() == local).then(|| a.value.to_string()))
}

/// Relationship id → target path inside the archive, from a `.rels` part.
fn relationships(xml: &[u8], base_dir: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) if e.local_name().as_ref() == "Relationship" => {
                if let (Some(id), Some(target)) = (attr(&e, "Id"), attr(&e, "Target")) {
                    if attr(&e, "TargetMode").as_deref() == Some("External") {
                        continue;
                    }
                    out.insert(id, join_path(base_dir, &target));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// `target` relative to `base_dir` inside the archive (`..` resolved, leading `/` = root).
fn join_path(base_dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        base_dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for piece in target.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// Pictures collected while reading, in order, under the image budget.
struct Pictures {
    max_side: u32,
    budget: u32,
    parts: Vec<Part>,
    skipped: u32,
}

impl Pictures {
    fn add(&mut self, zip: &mut Zip, path: &str, label: String) -> Option<String> {
        if self.budget == 0 {
            self.skipped += 1;
            return None;
        }
        let bytes = entry(zip, path, MAX_PICTURE_BYTES).ok().flatten()?;
        // Vector formats (emf, wmf, svg) are not decoded; leave them out quietly.
        let prepared = images::prepare(&bytes, self.max_side).ok()?;
        self.budget -= 1;
        self.parts.push(prepared.into_part(label.clone()));
        Some(label)
    }
}

/// An entity or character reference inside text (`&amp;`, `&#233;`).
fn push_ref(out: &mut String, r: &quick_xml::events::BytesRef<'_>) {
    if let Ok(Some(ch)) = r.resolve_char_ref() {
        out.push(ch);
        return;
    }
    match r.as_ref() {
        "amp" => out.push('&'),
        "lt" => out.push('<'),
        "gt" => out.push('>'),
        "quot" => out.push('"'),
        "apos" => out.push('\''),
        _ => {}
    }
}

/// One table being collected.
#[derive(Default)]
struct TableState {
    rows: Vec<Vec<String>>,
    row: Vec<String>,
    cell: String,
}

fn render_table(rows: &[Vec<String>]) -> String {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    for (i, row) in rows.iter().enumerate() {
        let cells: Vec<String> = (0..width)
            .map(|c| crate::table::escape(row.get(c).map_or("", String::as_str)))
            .collect();
        let _ = writeln!(out, "| {} |", cells.join(" | "));
        if i == 0 {
            let _ = writeln!(out, "|{}", "---|".repeat(width));
        }
    }
    out
}

/// Converts a `.docx`.
///
/// # Errors
/// `Invalid` when the file is not a readable Word document.
#[allow(clippy::too_many_lines)] // one pass over the document's XML events
pub fn docx(bytes: Vec<u8>, max_side: u32, max_images: u32) -> Result<Converted, MediaError> {
    let mut zip = open(bytes)?;
    let xml = entry(&mut zip, "word/document.xml", MAX_PART_BYTES)?.ok_or_else(|| {
        MediaError::Invalid("no word/document.xml: not a Word document".to_owned())
    })?;
    let rels = entry(&mut zip, "word/_rels/document.xml.rels", MAX_PART_BYTES)?
        .map(|r| relationships(&r, "word"))
        .unwrap_or_default();
    let mut pictures = Pictures {
        max_side,
        budget: max_images,
        parts: Vec::new(),
        skipped: 0,
    };
    let mut out = String::new();
    let mut para = String::new();
    let mut prefix = String::new();
    let mut in_text = false;
    let mut tables: Vec<TableState> = Vec::new();
    let mut picture_count = 0u32;
    let mut reader = Reader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|e| MediaError::Invalid(format!("word/document.xml: {e}")))?;
        match event {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                "p" => {
                    para.clear();
                    prefix.clear();
                }
                "pStyle" => {
                    let style = attr(&e, "val").unwrap_or_default().to_ascii_lowercase();
                    if style == "title" {
                        "# ".clone_into(&mut prefix);
                    } else if let Some(level) = style.strip_prefix("heading") {
                        let n: usize = level.trim().parse().unwrap_or(1).clamp(1, 6);
                        prefix = format!("{} ", "#".repeat((n + 1).min(6)));
                    } else if style.contains("list") {
                        "- ".clone_into(&mut prefix);
                    }
                }
                "numPr" if prefix.is_empty() => "- ".clone_into(&mut prefix),
                "t" => in_text = true,
                "tab" => para.push('\t'),
                "br" | "cr" => para.push('\n'),
                "tbl" => tables.push(TableState::default()),
                "blip" => {
                    if let Some(path) = attr(&e, "embed").and_then(|id| rels.get(&id).cloned()) {
                        picture_count += 1;
                        let label = format!("picture {picture_count} ({path})");
                        if let Some(label) = pictures.add(&mut zip, &path, label) {
                            let _ = write!(para, "[Image: {label}]");
                        }
                    }
                }
                _ => {}
            },
            Event::Text(t) if in_text => para.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if in_text => push_ref(&mut para, &r),
            Event::End(e) => match e.local_name().as_ref() {
                "t" => in_text = false,
                "p" => {
                    let text = para.trim();
                    if let Some(table) = tables.last_mut() {
                        if !table.cell.is_empty() && !text.is_empty() {
                            table.cell.push(' ');
                        }
                        table.cell.push_str(text);
                    } else if !text.is_empty() {
                        let _ = writeln!(out, "{prefix}{text}\n");
                    }
                    para.clear();
                }
                "tc" => {
                    if let Some(table) = tables.last_mut() {
                        let cell = std::mem::take(&mut table.cell);
                        table.row.push(cell);
                    }
                }
                "tr" => {
                    if let Some(table) = tables.last_mut() {
                        let row = std::mem::take(&mut table.row);
                        table.rows.push(row);
                    }
                }
                "tbl" => {
                    if let Some(table) = tables.pop() {
                        let md = render_table(&table.rows);
                        if let Some(outer) = tables.last_mut() {
                            // A nested table: flatten it into the outer cell.
                            outer.cell.push_str(&md.replace('\n', " "));
                        } else {
                            out.push_str(&md);
                            out.push('\n');
                        }
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    let mut parts = vec![Part::Text {
        text: out.trim_end().to_owned(),
    }];
    parts.extend(pictures.parts);
    Ok(Converted {
        kind: MediaKind::Docx,
        parts,
        omitted: (pictures.skipped > 0).then(|| {
            format!(
                "{} pictures (the image limit was reached)",
                pictures.skipped
            )
        }),
    })
}

/// The text paragraphs of a slide or notes part, and the relationship ids of its pictures.
fn slide_text(xml: &[u8]) -> Result<(Vec<String>, Vec<String>), MediaError> {
    let mut paragraphs = Vec::new();
    let mut pictures = Vec::new();
    let mut para = String::new();
    let mut in_text = false;
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|e| MediaError::Invalid(format!("slide: {e}")))?;
        match event {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                "t" => in_text = true,
                "br" => para.push('\n'),
                "blip" => {
                    if let Some(id) = attr(&e, "embed") {
                        pictures.push(id);
                    }
                }
                _ => {}
            },
            Event::Text(t) if in_text => para.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if in_text => push_ref(&mut para, &r),
            Event::End(e) => match e.local_name().as_ref() {
                "t" => in_text = false,
                "p" => {
                    let text = para.trim().to_owned();
                    if !text.is_empty() {
                        paragraphs.push(text);
                    }
                    para.clear();
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok((paragraphs, pictures))
}

/// Slide paths in presentation order: from `presentation.xml`'s slide list, else by number.
fn slide_order(zip: &mut Zip) -> Result<Vec<String>, MediaError> {
    let rels = entry(zip, "ppt/_rels/presentation.xml.rels", MAX_PART_BYTES)?
        .map(|r| relationships(&r, "ppt"))
        .unwrap_or_default();
    let mut ordered = Vec::new();
    if let Some(xml) = entry(zip, "ppt/presentation.xml", MAX_PART_BYTES)? {
        let mut reader = Reader::from_reader(xml.as_slice());
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e) | Event::Empty(e)) if e.local_name().as_ref() == "sldId" => {
                    // `r:id` (the relationship), not the numeric `id`.
                    if let Some(path) = e
                        .attributes()
                        .flatten()
                        .find_map(|a| {
                            (a.key.as_ref() != "id" && a.key.local_name().as_ref() == "id")
                                .then(|| a.value.to_string())
                        })
                        .and_then(|id| rels.get(&id).cloned())
                    {
                        ordered.push(path);
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
    }
    if ordered.is_empty() {
        let mut numbered: Vec<(u32, String)> = zip
            .file_names()
            .filter_map(|n| {
                let n = n.ok()?;
                let num = n.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?;
                Some((num.parse().ok()?, n.to_string()))
            })
            .collect();
        numbered.sort();
        ordered = numbered.into_iter().map(|(_, n)| n).collect();
    }
    Ok(ordered)
}

fn rels_path(part: &str) -> (String, String) {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    (format!("{dir}/_rels/{file}.rels"), dir.to_owned())
}

/// Converts a `.pptx`: slides `range.pages` (default `default_slides`), each with its text,
/// its speaker notes and its pictures.
///
/// # Errors
/// `Invalid` when the file is not a readable presentation.
pub fn pptx(
    bytes: Vec<u8>,
    range: &Range,
    default_slides: u32,
    max_side: u32,
    max_images: u32,
) -> Result<Converted, MediaError> {
    let mut zip = open(bytes)?;
    let slides = slide_order(&mut zip)?;
    if slides.is_empty() {
        return Err(MediaError::Invalid(
            "no slides found: not a PowerPoint presentation".to_owned(),
        ));
    }
    let total = u32::try_from(slides.len()).unwrap_or(u32::MAX);
    let (first, last) = match range.pages {
        Some((a, b)) => (a.max(1), b.max(a.max(1)).min(total)),
        None => (1, default_slides.max(1).min(total)),
    };
    let mut pictures = Pictures {
        max_side,
        budget: max_images,
        parts: Vec::new(),
        skipped: 0,
    };
    let mut out = format!("Presentation with {total} slides.\n\n");
    if first > total {
        let _ = writeln!(out, "(no slide {first}; it has {total})");
    }
    for n in first..=last {
        let Some(path) = slides.get(n as usize - 1) else {
            break;
        };
        let Some(xml) = entry(&mut zip, path, MAX_PART_BYTES)? else {
            continue;
        };
        let (rels_file, dir) = rels_path(path);
        let rels = entry(&mut zip, &rels_file, MAX_PART_BYTES)?
            .map(|r| relationships(&r, &dir))
            .unwrap_or_default();
        let (paragraphs, picture_ids) = slide_text(&xml)?;
        let _ = writeln!(out, "## Slide {n}\n");
        for p in &paragraphs {
            let _ = writeln!(out, "{p}\n");
        }
        for (i, id) in picture_ids.iter().enumerate() {
            if let Some(target) = rels.get(id).cloned() {
                let label = format!("slide {n}, picture {}", i + 1);
                if let Some(label) = pictures.add(&mut zip, &target, label) {
                    let _ = writeln!(out, "[Image: {label}]\n");
                }
            }
        }
        if let Some(notes) = rels.values().find(|t| t.contains("notesSlides/")).cloned()
            && let Some(xml) = entry(&mut zip, &notes, MAX_PART_BYTES)?
        {
            let (notes, _) = slide_text(&xml)?;
            // The first paragraph of a notes page is often the slide number placeholder.
            let notes: Vec<&String> = notes.iter().filter(|p| p.parse::<u32>().is_err()).collect();
            if !notes.is_empty() {
                let joined: Vec<&str> = notes.iter().map(|s| s.as_str()).collect();
                let _ = writeln!(out, "Notes: {}\n", joined.join(" "));
            }
        }
    }
    let mut omitted = Vec::new();
    if last < total && first <= total {
        omitted.push(format!(
            "slides {}–{total} (read with pages \"{}-{}\")",
            last + 1,
            last + 1,
            (last + 1 + (last - first)).min(total)
        ));
    }
    if first > 1 && first <= total {
        omitted.push(format!("slides 1–{}", first - 1));
    }
    if pictures.skipped > 0 {
        omitted.push(format!(
            "{} pictures (the image limit was reached)",
            pictures.skipped
        ));
    }
    let mut parts = vec![Part::Text {
        text: out.trim_end().to_owned(),
    }];
    parts.extend(pictures.parts);
    Ok(Converted {
        kind: MediaKind::Pptx,
        parts,
        omitted: (!omitted.is_empty()).then(|| omitted.join("; ")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_join_like_the_office_formats_expect() {
        assert_eq!(
            join_path("word", "media/image1.png"),
            "word/media/image1.png"
        );
        assert_eq!(join_path("ppt/slides", "../media/a.png"), "ppt/media/a.png");
        assert_eq!(
            join_path("ppt/slides", "/ppt/media/a.png"),
            "ppt/media/a.png"
        );
        assert_eq!(join_path("a", "../../../etc/passwd"), "etc/passwd");
        assert_eq!(
            rels_path("ppt/slides/slide2.xml"),
            (
                "ppt/slides/_rels/slide2.xml.rels".to_owned(),
                "ppt/slides".to_owned()
            )
        );
    }

    #[test]
    fn tables_render_with_a_header_rule() {
        let md = render_table(&[vec!["a".into(), "b".into()], vec!["1".into()]]);
        assert_eq!(md, "| a | b |\n|---|---|\n| 1 |  |\n");
        assert_eq!(render_table(&[]), "");
    }

    #[test]
    fn non_zip_bytes_are_invalid() {
        assert!(matches!(
            docx(b"hello".to_vec(), 100, 1),
            Err(MediaError::Invalid(_))
        ));
        assert!(matches!(
            pptx(b"hello".to_vec(), &Range::default(), 5, 100, 1),
            Err(MediaError::Invalid(_))
        ));
    }
}
