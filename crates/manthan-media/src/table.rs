//! Tables as Markdown, with a schema line per column, for spreadsheets and CSV.

use std::fmt::Write as _;

/// The kind of values in a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    /// Empty.
    Empty,
    /// A whole or decimal number.
    Number,
    /// `true`/`false`.
    Bool,
    /// A date or time.
    Date,
    /// Text.
    Text,
}

impl CellKind {
    fn name(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Number => "number",
            Self::Bool => "boolean",
            Self::Date => "date",
            Self::Text => "text",
        }
    }
}

/// One cell: its text and its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// Shown text.
    pub text: String,
    /// Kind.
    pub kind: CellKind,
}

impl Cell {
    /// A cell whose kind is guessed from its text (CSV).
    #[must_use]
    pub fn guess(text: &str) -> Self {
        let t = text.trim();
        let kind = if t.is_empty() {
            CellKind::Empty
        } else if t.replace([',', '_'], "").parse::<f64>().is_ok() {
            CellKind::Number
        } else if t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false") {
            CellKind::Bool
        } else if looks_like_date(t) {
            CellKind::Date
        } else {
            CellKind::Text
        };
        Self {
            text: text.to_owned(),
            kind,
        }
    }
}

fn looks_like_date(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// A table: header (first row) and data rows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Table {
    /// Rows, the first being the header.
    pub rows: Vec<Vec<Cell>>,
}

/// What [`Table::render`] showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// First data row shown (1-based), `0` when none.
    pub first: usize,
    /// Last data row shown.
    pub last: usize,
    /// Data rows in the table.
    pub total: usize,
}

impl Table {
    /// Data rows (all but the header).
    #[must_use]
    pub fn data_rows(&self) -> usize {
        self.rows.len().saturating_sub(1)
    }

    /// The column summary and the data rows `rows` (1-based, inclusive), as Markdown.
    /// `total` is the number of data rows in the whole table (more than are kept).
    #[must_use]
    pub fn render(&self, rows: (usize, usize), total: usize) -> (String, Shown) {
        let width = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        let total = total.max(self.data_rows());
        let mut out = String::new();
        if width == 0 {
            out.push_str("(empty)\n");
            return (
                out,
                Shown {
                    first: 0,
                    last: 0,
                    total: 0,
                },
            );
        }
        let header: Vec<String> = (0..width)
            .map(|c| {
                self.rows
                    .first()
                    .and_then(|r| r.get(c))
                    .map(|cell| cell.text.trim().to_owned())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| column_name(c))
            })
            .collect();
        let _ = writeln!(out, "{total} rows × {width} columns. Columns:");
        for (c, name) in header.iter().enumerate() {
            let _ = writeln!(out, "- {}: {}", escape(name), self.column_kind(c).name());
        }
        out.push('\n');
        let first = rows.0.max(1);
        let last = rows.1.min(self.data_rows());
        let _ = writeln!(
            out,
            "| {} |",
            header
                .iter()
                .map(|h| escape(h))
                .collect::<Vec<_>>()
                .join(" | ")
        );
        let _ = writeln!(out, "|{}", "---|".repeat(width));
        if first <= last {
            for row in &self.rows[first..=last] {
                let cells: Vec<String> = (0..width)
                    .map(|c| {
                        row.get(c)
                            .map(|cell| escape(&cell.text))
                            .unwrap_or_default()
                    })
                    .collect();
                let _ = writeln!(out, "| {} |", cells.join(" | "));
            }
        }
        let shown = if first <= last {
            Shown { first, last, total }
        } else {
            Shown {
                first: 0,
                last: 0,
                total,
            }
        };
        (out, shown)
    }

    fn column_kind(&self, c: usize) -> CellKind {
        let mut kind = CellKind::Empty;
        for row in self.rows.iter().skip(1) {
            let k = row.get(c).map_or(CellKind::Empty, |cell| cell.kind);
            kind = match (kind, k) {
                (a, CellKind::Empty) => a,
                (CellKind::Empty, b) => b,
                (a, b) if a == b => a,
                _ => CellKind::Text,
            };
        }
        kind
    }
}

/// `A`, `B`, …, `Z`, `AA`, … for column `c` (0-based).
#[must_use]
pub fn column_name(c: usize) -> String {
    let mut n = c + 1;
    let mut name = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        name.push(b'A' + u8::try_from(rem).unwrap_or(0));
        n = (n - 1) / 26;
    }
    name.reverse();
    String::from_utf8(name).unwrap_or_default()
}

/// Cell text safe inside a Markdown table row.
#[must_use]
pub fn escape(text: &str) -> String {
    let one_line: String = text
        .trim()
        .replace("\r\n", " ")
        .replace(['\n', '\r'], " ")
        .replace('|', "\\|");
    if one_line.chars().count() > 200 {
        let mut cut: String = one_line.chars().take(200).collect();
        cut.push('…');
        cut
    } else {
        one_line
    }
}

/// Parses CSV (RFC 4180 quoting) with `delimiter`. At most `max_rows` rows are kept; the
/// returned count is every row in the text.
#[must_use]
pub fn parse_csv(text: &str, delimiter: char, max_rows: usize) -> (Table, usize) {
    let mut rows = Vec::new();
    let mut row: Vec<Cell> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut count = 0usize;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut pending = false;
    let end_row = |row: &mut Vec<Cell>, rows: &mut Vec<Vec<Cell>>, count: &mut usize| {
        if *count < max_rows {
            rows.push(std::mem::take(row));
        } else {
            row.clear();
        }
        *count += 1;
    };
    while let Some(ch) = chars.next() {
        pending = true;
        if quoted {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            quoted = true;
        } else if ch == delimiter {
            row.push(Cell::guess(&std::mem::take(&mut field)));
        } else if ch == '\n' || ch == '\r' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(Cell::guess(&std::mem::take(&mut field)));
            end_row(&mut row, &mut rows, &mut count);
            pending = false;
        } else {
            field.push(ch);
        }
    }
    if pending {
        row.push(Cell::guess(&field));
        end_row(&mut row, &mut rows, &mut count);
    }
    (Table { rows }, count)
}

/// The delimiter of a CSV text: tab for `.tsv`, else whichever of `,` `;` `\t` is most common
/// in the first line.
#[must_use]
pub fn sniff_delimiter(text: &str, tsv: bool) -> char {
    if tsv {
        return '\t';
    }
    let first = text.lines().next().unwrap_or_default();
    [',', ';', '\t']
        .into_iter()
        .max_by_key(|d| first.matches(*d).count())
        .filter(|d| first.contains(*d))
        .unwrap_or(',')
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn csv_quotes_newlines_and_doubled_quotes() {
        let text = "name,qty,note\r\n\"Smith, J\",3,\"said \"\"hi\"\"\"\nLee,4,\"two\nlines\"\n";
        let (table, count) = parse_csv(text, ',', 100);
        assert_eq!(count, 3);
        assert_eq!(table.rows[1][0].text, "Smith, J");
        assert_eq!(table.rows[1][2].text, "said \"hi\"");
        assert_eq!(table.rows[2][2].text, "two\nlines");
        let (md, shown) = table.render((1, 10), 2);
        assert_eq!(
            shown,
            Shown {
                first: 1,
                last: 2,
                total: 2
            }
        );
        assert!(md.contains("- qty: number"), "{md}");
        assert!(md.contains("| Lee | 4 | two lines |"), "{md}");
    }

    #[test]
    fn rows_beyond_the_cap_are_counted_not_kept() {
        let text = (0..50).fold(String::new(), |mut t, i| {
            let _ = writeln!(t, "{i};x");
            t
        });
        assert_eq!(sniff_delimiter(&text, false), ';');
        let (table, count) = parse_csv(&text, ';', 10);
        assert_eq!((table.rows.len(), count), (10, 50));
    }

    #[test]
    fn render_windows_and_kinds() {
        let (table, _) = parse_csv("a,b,c\n1,2026-01-02,x\n2,,true\n3,2026-02-03,4\n", ',', 100);
        let (md, shown) = table.render((2, 2), 3);
        assert_eq!(
            shown,
            Shown {
                first: 2,
                last: 2,
                total: 3
            }
        );
        assert!(md.contains("- a: number\n- b: date\n- c: text"), "{md}");
        assert!(
            md.contains("| 2 |  | true |") && !md.contains("| 1 |"),
            "{md}"
        );
        let (_, none) = table.render((10, 20), 3);
        assert_eq!(none.first, 0);
        assert_eq!(Table::default().render((1, 5), 0).1.total, 0);
    }

    #[test]
    fn names_and_escapes() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(escape("a|b\nc"), "a\\|b c");
        assert_eq!(escape(&"x".repeat(300)).chars().count(), 201);
        assert_eq!(sniff_delimiter("a\tb", true), '\t');
        assert_eq!(sniff_delimiter("plain", false), ',');
    }
}
