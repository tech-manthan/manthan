//! Spreadsheets (xlsx, xlsm, xls, ods through `calamine`) and CSV/TSV: per sheet the column
//! names and kinds, then a window of rows as a Markdown table.

use std::fmt::Write as _;
use std::io::Cursor;

use calamine::{Data, Reader as _, open_workbook_auto_from_rs};

use crate::table::{Cell, CellKind, Table, parse_csv, sniff_delimiter};
use crate::{Converted, MediaError, MediaKind, Part, Range};

fn window(range: &Range, default_rows: u32) -> (usize, usize) {
    match range.pages {
        Some((a, b)) => (a.max(1) as usize, b.max(a.max(1)) as usize),
        None => (1, default_rows.max(1) as usize),
    }
}

fn cell_of(data: &Data) -> Cell {
    let (text, kind) = match data {
        Data::Empty => (String::new(), CellKind::Empty),
        Data::Int(i) => (i.to_string(), CellKind::Number),
        Data::Float(f) => (format_float(*f), CellKind::Number),
        Data::Bool(b) => (b.to_string(), CellKind::Bool),
        Data::String(s) => return Cell::guess(s),
        Data::DateTime(d) => (excel_date(d.as_f64()), CellKind::Date),
        Data::DateTimeIso(s) | Data::DurationIso(s) => (s.clone(), CellKind::Date),
        Data::Error(e) => (format!("#{e:?}"), CellKind::Text),
    };
    Cell { text, kind }
}

/// An Excel date serial (days since 1899-12-30) as `YYYY-MM-DD[ HH:MM:SS]`.
fn excel_date(serial: f64) -> String {
    if !(0.0..2_958_466.0).contains(&serial) {
        return format_float(serial);
    }
    #[allow(clippy::cast_possible_truncation)] // checked range above
    let days = serial.floor() as i64;
    #[allow(clippy::cast_possible_truncation)]
    let secs = ((serial - serial.floor()) * 86_400.0).round() as i64;
    let (y, m, d) = civil_from_days(days - 25_569);
    if secs == 0 {
        format!("{y:04}-{m:02}-{d:02}")
    } else {
        format!(
            "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
            secs / 3600,
            secs % 3600 / 60,
            secs % 60
        )
    }
}

/// Year, month, day of `days` since 1970-01-01 (proleptic Gregorian).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn format_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{f:.0}")
    } else {
        let s = format!("{f:.10}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn sheet_section(
    out: &mut String,
    omitted: &mut Vec<String>,
    title: Option<&str>,
    table: &Table,
    total_rows: usize,
    rows: (usize, usize),
) {
    if let Some(title) = title {
        let _ = writeln!(out, "## Sheet {title}\n");
    }
    let (md, shown) = table.render(rows, total_rows);
    out.push_str(&md);
    let name = title.map_or(String::new(), |t| format!(" of sheet {t}"));
    if shown.first == 0 && total_rows > 0 {
        let _ = writeln!(
            out,
            "(no rows in {}–{}{name}; it has {total_rows})",
            rows.0, rows.1
        );
    } else if shown.first > 0 && shown.last < total_rows {
        let next = shown.last + 1;
        let span = rows.1 - rows.0;
        omitted.push(format!(
            "rows {next}–{total_rows}{name} (read with pages \"{next}-{}\")",
            (next + span).min(total_rows)
        ));
    }
    if shown.first > 1 {
        omitted.push(format!("rows 1–{}{name}", shown.first - 1));
    }
    out.push('\n');
}

/// Converts a workbook.
///
/// # Errors
/// `Invalid` when the file is not a workbook calamine can read.
pub fn workbook(bytes: Vec<u8>, range: &Range, default_rows: u32) -> Result<Converted, MediaError> {
    let mut book = open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|e| MediaError::Invalid(format!("spreadsheet: {e}")))?;
    let rows = window(range, default_rows);
    let names = book.sheet_names();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Workbook with {} sheet(s): {}\n",
        names.len(),
        names.join(", ")
    );
    let mut omitted = Vec::new();
    for name in &names {
        let data = match book.worksheet_range(name) {
            Ok(r) => r,
            Err(e) => {
                let _ = writeln!(out, "## Sheet {name}\n\n(cannot read: {e})\n");
                continue;
            }
        };
        let total = data.height();
        let table = Table {
            rows: data
                .rows()
                .take(rows.1.saturating_add(1))
                .map(|r| r.iter().map(cell_of).collect())
                .collect(),
        };
        sheet_section(
            &mut out,
            &mut omitted,
            Some(name),
            &table,
            total.saturating_sub(1),
            rows,
        );
    }
    Ok(Converted {
        kind: MediaKind::Xlsx,
        parts: vec![Part::Text {
            text: out.trim_end().to_owned(),
        }],
        omitted: (!omitted.is_empty()).then(|| omitted.join("; ")),
    })
}

/// Converts CSV or TSV text.
#[must_use]
pub fn csv(bytes: &[u8], tsv: bool, range: &Range, default_rows: u32) -> Converted {
    let text = String::from_utf8_lossy(bytes);
    let rows = window(range, default_rows);
    let delimiter = sniff_delimiter(&text, tsv);
    let (table, count) = parse_csv(&text, delimiter, rows.1.saturating_add(1));
    let mut out = String::new();
    let mut omitted = Vec::new();
    sheet_section(
        &mut out,
        &mut omitted,
        None,
        &table,
        count.saturating_sub(1),
        rows,
    );
    Converted {
        kind: MediaKind::Csv,
        parts: vec![Part::Text {
            text: out.trim_end().to_owned(),
        }],
        omitted: (!omitted.is_empty()).then(|| omitted.join("; ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(c: &Converted) -> &str {
        match &c.parts[0] {
            Part::Text { text } => text,
            Part::Image { .. } => "",
        }
    }

    #[test]
    fn csv_window_and_omitted_hint() {
        let text: String = std::iter::once("id,name\n".to_owned())
            .chain((1..=30).map(|i| format!("{i},n{i}\n")))
            .collect();
        let c = csv(text.as_bytes(), false, &Range::default(), 10);
        let md = text_of(&c);
        assert!(
            md.contains("30 rows × 2 columns") && md.contains("| 10 | n10 |"),
            "{md}"
        );
        assert!(!md.contains("| 11 |"), "{md}");
        assert_eq!(
            c.omitted.as_deref(),
            Some("rows 11–30 (read with pages \"11-20\")")
        );
        let later = csv(
            text.as_bytes(),
            false,
            &Range {
                pages: Some((25, 40)),
                seconds: None,
            },
            10,
        );
        let md = text_of(&later);
        assert!(
            md.contains("| 30 | n30 |") && !md.contains("| 24 |"),
            "{md}"
        );
        assert_eq!(later.omitted.as_deref(), Some("rows 1–24"));
        let beyond = csv(
            text.as_bytes(),
            false,
            &Range {
                pages: Some((90, 95)),
                seconds: None,
            },
            10,
        );
        assert!(text_of(&beyond).contains("(no rows in 90–95; it has 30)"));
    }

    #[test]
    fn dates_and_floats_read_naturally() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(excel_date(45_292.0), "2024-01-01");
        assert_eq!(excel_date(45_292.5), "2024-01-01 12:00:00");
        assert_eq!(format_float(3.0), "3");
        assert_eq!(format_float(2.5), "2.5");
        assert_eq!(format_float(0.1 + 0.2), "0.3");
    }

    #[test]
    fn garbage_is_not_a_workbook() {
        assert!(matches!(
            workbook(b"not a workbook".to_vec(), &Range::default(), 10),
            Err(MediaError::Invalid(_))
        ));
    }
}
