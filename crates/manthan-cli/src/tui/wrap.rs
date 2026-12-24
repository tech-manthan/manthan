//! Word wrapping of styled lines to a width (so the transcript knows its height and can
//! scroll from the bottom).

use ratatui::text::{Line, Span};

/// Wraps `line` to `width` columns: at spaces where possible, inside words otherwise.
pub fn wrap(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    if line.width() <= width {
        return vec![line.clone()];
    }
    // Tokens: runs of spaces or of non-spaces, each with its style.
    let mut tokens: Vec<Span<'static>> = Vec::new();
    for span in &line.spans {
        let mut current = String::new();
        let mut space = None;
        for c in span.content.chars() {
            let is_space = c == ' ';
            if space.is_some_and(|s| s != is_space) {
                tokens.push(Span::styled(std::mem::take(&mut current), span.style));
            }
            space = Some(is_space);
            current.push(c);
        }
        if !current.is_empty() {
            tokens.push(Span::styled(current, span.style));
        }
    }
    let mut out = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for token in tokens {
        let is_space = token.content.starts_with(' ');
        let w = token.width();
        if used + w <= width {
            used += w;
            row.push(token);
            continue;
        }
        if is_space {
            push_row(&mut out, &mut row);
            used = 0;
            continue;
        }
        if w <= width {
            if !row.is_empty() {
                push_row(&mut out, &mut row);
            }
            used = w;
            row.push(token);
            continue;
        }
        // A word longer than the line: split it by characters.
        let mut piece = String::new();
        for c in token.content.chars() {
            let cw = Span::raw(c.to_string()).width();
            if used + cw > width {
                if !piece.is_empty() {
                    row.push(Span::styled(std::mem::take(&mut piece), token.style));
                }
                push_row(&mut out, &mut row);
                used = 0;
            }
            piece.push(c);
            used += cw;
        }
        if !piece.is_empty() {
            row.push(Span::styled(piece, token.style));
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
}
