//! Word wrapping of styled lines to a width (so the transcript knows its height and can
//! scroll from the bottom).

use ratatui::text::{Line, Span};

/// Columns between tab stops.
pub const TAB_WIDTH: usize = 4;

/// Whether `c` cannot be drawn as it is: a control character (a tab included).
fn is_control(c: char) -> bool {
    c.is_control()
}

/// `text` as it can be drawn: tabs expanded to the next stop of [`TAB_WIDTH`] columns
/// (counted from `column`), carriage returns dropped, and every other control character
/// shown as its Unicode picture (`␛` for escape), so text from a model or a command can never
/// move the cursor or change the terminal, and nothing in it goes missing on screen.
pub fn printable(text: &str, column: usize) -> String {
    if !text.chars().any(is_control) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut col = column;
    for c in text.chars() {
        match c {
            '\t' => {
                let n = TAB_WIDTH - col % TAB_WIDTH;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            '\r' => {}
            '\n' => {
                out.push(' ');
                col += 1;
            }
            c if (c as u32) < 0x20 => {
                out.push(char::from_u32(0x2400 + c as u32).unwrap_or('?'));
                col += 1;
            }
            '\u{7f}' => {
                out.push('␡');
                col += 1;
            }
            c if c.is_control() => {
                out.push('\u{fffd}');
                col += 1;
            }
            c => {
                out.push(c);
                col += Span::raw(c.to_string()).width();
            }
        }
    }
    out
}

/// `line` with every span made [`printable`] (tab stops counted across the spans).
pub fn printable_line(line: &Line<'static>) -> Line<'static> {
    if !line.spans.iter().any(|s| s.content.chars().any(is_control)) {
        return line.clone();
    }
    let mut column = 0;
    let spans: Vec<Span<'static>> = line
        .spans
        .iter()
        .map(|s| {
            let text = printable(&s.content, column);
            column += Span::raw(text.clone()).width();
            Span::styled(text, s.style)
        })
        .collect();
    Line::from(spans).style(line.style)
}

/// Wraps `line` to `width` columns: at spaces where possible, inside words otherwise.
/// Continuation rows keep the line's indent (its leading spaces, quote bars `│ ` and list
/// marker), so a wrapped list item, quote or indented panel line stays in its column.
pub fn wrap(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let line = &printable_line(line);
    if line.width() <= width {
        return vec![plain_spaces(line)];
    }
    let hang = hanging_indent(line).filter(|h| Span::raw(h.clone()).width() * 2 <= width);
    let rows = wrap_rows(
        line,
        width,
        hang.as_ref().map_or(0, |h| Span::raw(h.clone()).width()),
    );
    let rows = rows
        .into_iter()
        .map(|row| plain_spaces(&row))
        .collect::<Vec<_>>();
    match hang {
        Some(indent) => rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                if i == 0 {
                    row
                } else {
                    let style = row.spans.first().map(|s| s.style).unwrap_or_default();
                    let mut spans = vec![Span::styled(indent.clone(), style)];
                    spans.extend(row.spans);
                    Line::from(spans)
                }
            })
            .collect(),
        None => rows,
    }
}

/// `line` with no-break spaces (which keep a key and its word together while wrapping) drawn
/// as ordinary spaces.
fn plain_spaces(line: &Line<'static>) -> Line<'static> {
    if !line.spans.iter().any(|s| s.content.contains('\u{a0}')) {
        return line.clone();
    }
    let spans: Vec<Span<'static>> = line
        .spans
        .iter()
        .map(|s| Span::styled(s.content.replace('\u{a0}', " "), s.style))
        .collect();
    Line::from(spans).style(line.style)
}

/// The indent continuation rows of `line` get: its leading spaces and `│ ` quote bars as they
/// are, and a list marker (`• `, `- `, `* `, `12. `) or prompt mark (`› `, `· `, `! `, `✗ `)
/// after them as spaces of the same width. `None` when there is none.
fn hanging_indent(line: &Line<'static>) -> Option<String> {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let mut indent = String::new();
    let mut rest = text.as_str();
    loop {
        if let Some(r) = rest.strip_prefix(' ') {
            indent.push(' ');
            rest = r;
        } else if let Some(r) = rest.strip_prefix("│ ") {
            indent.push_str("│ ");
            rest = r;
        } else {
            break;
        }
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let marker = if digits > 0 && digits < 4 && rest[digits..].starts_with(". ") {
        digits + 2
    } else if ["• ", "- ", "* ", "› ", "· ", "! ", "✗ ", "│ "]
        .iter()
        .any(|m| rest.starts_with(m))
    {
        rest.chars().next().map_or(0, char::len_utf8) + 1
    } else {
        0
    };
    let marker_width = Span::raw(rest[..marker].to_owned()).width();
    indent.extend(std::iter::repeat_n(' ', marker_width));
    (!indent.is_empty()).then_some(indent)
}

/// Wraps `line` into rows: the first `width` wide, the others `width - hang`. A word is a run
/// of non-space text even across styles (`[e]` and ` edit` are separate, but `**bold**,` is
/// one word), so a styled piece never leaves its punctuation behind.
fn wrap_rows(line: &Line<'static>, width: usize, hang: usize) -> Vec<Line<'static>> {
    let first_width = width;
    let rest_width = width.saturating_sub(hang).max(1);
    // Tokens: runs of spaces or of non-spaces, as styled pieces.
    let mut tokens: Vec<(bool, Vec<Span<'static>>)> = Vec::new();
    for span in &line.spans {
        let mut current = String::new();
        let mut space = None;
        let flush =
            |current: &mut String, is_space: bool, tokens: &mut Vec<(bool, Vec<Span<'static>>)>| {
                if current.is_empty() {
                    return;
                }
                let piece = Span::styled(std::mem::take(current), span.style);
                match tokens.last_mut() {
                    Some((last_space, pieces)) if *last_space == is_space => pieces.push(piece),
                    _ => tokens.push((is_space, vec![piece])),
                }
            };
        for c in span.content.chars() {
            let is_space = c == ' ';
            if let Some(s) = space
                && s != is_space
            {
                flush(&mut current, s, &mut tokens);
            }
            space = Some(is_space);
            current.push(c);
        }
        if let Some(s) = space {
            flush(&mut current, s, &mut tokens);
        }
    }
    let mut out = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    let mut width = first_width;
    for (is_space, pieces) in tokens {
        if !out.is_empty() {
            width = rest_width;
        }
        let w: usize = pieces.iter().map(Span::width).sum();
        if used + w <= width {
            used += w;
            row.extend(pieces);
            continue;
        }
        if is_space {
            push_row(&mut out, &mut row);
            used = 0;
            continue;
        }
        if w <= rest_width {
            if !row.is_empty() {
                push_row(&mut out, &mut row);
                width = rest_width;
            }
            used = w;
            row.extend(pieces);
            continue;
        }
        // A word longer than a line: split it by characters.
        for piece in pieces {
            let mut part = String::new();
            for c in piece.content.chars() {
                let cw = Span::raw(c.to_string()).width();
                if used + cw > width {
                    if !part.is_empty() {
                        row.push(Span::styled(std::mem::take(&mut part), piece.style));
                    }
                    push_row(&mut out, &mut row);
                    width = rest_width;
                    used = 0;
                }
                part.push(c);
                used += cw;
            }
            if !part.is_empty() {
                row.push(Span::styled(part, piece.style));
            }
        }
    }
    if !row.is_empty() {
        push_row(&mut out, &mut row);
    }
    if out.is_empty() {
        out.push(Line::default());
    }
    out
}

fn push_row(out: &mut Vec<Line<'static>>, row: &mut Vec<Span<'static>>) {
    while row.last().is_some_and(|s| s.content.trim().is_empty()) {
        row.pop();
    }
    out.push(Line::from(std::mem::take(row)));
}

/// Wraps `line` at exactly `width` columns, inside words too (the input box: the cursor's
/// row and column follow from the text before it, see [`cursor_at`]).
pub fn wrap_chars(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let line = printable_line(line);
    let mut out = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for span in &line.spans {
        let mut piece = String::new();
        for c in span.content.chars() {
            let cw = Span::raw(c.to_string()).width();
            if used + cw > width {
                if !piece.is_empty() {
                    row.push(Span::styled(std::mem::take(&mut piece), span.style));
                }
                out.push(Line::from(std::mem::take(&mut row)));
                used = 0;
            }
            piece.push(c);
            used += cw;
        }
        if !piece.is_empty() {
            row.push(Span::styled(piece, span.style));
        }
    }
    if !row.is_empty() || out.is_empty() {
        out.push(Line::from(row));
    }
    out
}

/// Where the cursor goes after `before` (the input up to the cursor) in a box `width` columns
/// wide wrapped by [`wrap_chars`]: `(row, column)`.
pub fn cursor_at(before: &str, width: usize) -> (usize, usize) {
    let width = width.max(1);
    let mut row = 0;
    let mut col = 0;
    for (i, line) in before.split('\n').enumerate() {
        if i > 0 {
            row += 1;
            col = 0;
        }
        for c in printable(line, 0).chars() {
            let cw = Span::raw(c.to_string()).width();
            if col + cw > width {
                row += 1;
                col = 0;
            }
            col += cw;
        }
    }
    if col >= width {
        row += 1;
        col = 0;
    }
    (row, col)
}

/// Wraps every line.
pub fn wrap_all(lines: &[Line<'static>], width: usize) -> Vec<Line<'static>> {
    lines.iter().flat_map(|l| wrap(l, width)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn wraps_at_spaces_and_splits_long_words() {
        let line = Line::from("the quick brown fox jumps");
        assert_eq!(
            text(&wrap(&line, 10)),
            vec!["the quick", "brown fox", "jumps"]
        );
        let long = Line::from("abcdefghijkl xy");
        assert_eq!(text(&wrap(&long, 5)), vec!["abcde", "fghij", "kl xy"]);
        assert_eq!(text(&wrap(&Line::from("short"), 80)), vec!["short"]);
        assert_eq!(text(&wrap(&Line::default(), 10)), vec![""]);
    }

    #[test]
    fn styled_pieces_of_one_word_stay_together() {
        let bold = ratatui::style::Style::default().bold();
        let line = Line::from(vec![
            Span::raw("aaaa "),
            Span::styled("bold", bold),
            Span::raw(", next"),
        ]);
        assert_eq!(text(&wrap(&line, 8)), vec!["aaaa", "bold,", "next"]);
        // A no-break space keeps a key with its word, and is drawn as a space.
        let keys = Line::from(vec![
            Span::styled("[y]", bold),
            Span::raw("\u{a0}once  "),
            Span::styled("[e]", bold),
            Span::raw("\u{a0}edit"),
        ]);
        assert_eq!(text(&wrap(&keys, 10)), vec!["[y] once", "[e] edit"]);
        assert_eq!(text(&wrap(&keys, 40)), vec!["[y] once  [e] edit"]);
    }

    #[test]
    fn keeps_styles() {
        let line = Line::from(vec![
            Span::styled("bold words", ratatui::style::Style::default().bold()),
            Span::raw(" plain words"),
        ]);
        let wrapped = wrap(&line, 11);
        assert_eq!(text(&wrapped), vec!["bold words", "plain words"]);
        assert!(
            wrapped[0].spans[0]
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
    }

    #[test]
    fn tabs_and_control_characters_are_made_printable() {
        assert_eq!(printable("a\tb", 0), "a   b");
        assert_eq!(printable("     1\thello", 0), "     1  hello");
        assert_eq!(printable("\tx", 2), "  x");
        assert_eq!(
            printable("red \u{1b}[31m bell\u{7}\r", 0),
            "red ␛[31m bell␇"
        );
        assert_eq!(printable("plain", 0), "plain");
        let line = Line::from(vec![Span::raw("ab"), Span::raw("\tc")]);
        assert_eq!(text(&[printable_line(&line)]), vec!["ab  c"]);
    }

    #[test]
    fn continuation_rows_keep_the_indent() {
        let item = Line::from("• first item with enough words to wrap");
        assert_eq!(
            text(&wrap(&item, 20)),
            vec!["• first item with", "  enough words to", "  wrap"]
        );
        let nested = Line::from("    12. numbered item that wraps around");
        assert_eq!(
            text(&wrap(&nested, 24)),
            vec![
                "    12. numbered item",
                "        that wraps",
                "        around"
            ]
        );
        let quote = Line::from("│ a quoted line that wraps around");
        assert_eq!(
            text(&wrap(&quote, 16)),
            vec!["│ a quoted line", "│ that wraps", "│ around"]
        );
        let output = Line::from("  │ tool output that is long enough");
        assert_eq!(
            text(&wrap(&output, 20)),
            vec!["  │ tool output that", "  │ is long enough"]
        );
        // An indent wider than half the width is not repeated.
        let deep = Line::from(format!("{}deep words here", " ".repeat(8)));
        assert_eq!(text(&wrap(&deep, 12)).len(), 2);
        assert_eq!(text(&wrap(&deep, 12))[1], "words here");
    }

    #[test]
    fn the_input_wraps_by_character_and_the_cursor_follows() {
        let line = Line::from("abcdef ghij");
        assert_eq!(text(&wrap_chars(&line, 4)), vec!["abcd", "ef g", "hij"]);
        assert_eq!(cursor_at("abcdef g", 4), (2, 0));
        assert_eq!(cursor_at("abc", 4), (0, 3));
        assert_eq!(cursor_at("abcd", 4), (1, 0));
        assert_eq!(cursor_at("ab\ncd", 4), (1, 2));
        // Wide characters do not straddle the edge.
        assert_eq!(
            text(&wrap_chars(&Line::from("ab日本"), 3)),
            vec!["ab", "日", "本"]
        );
        assert_eq!(cursor_at("ab日", 3), (1, 2));
        assert_eq!(cursor_at("a\tb", 10), (0, 5));
    }
}
