//! Markdown to styled terminal lines (pulldown-cmark). Re-parsed on every frame while text
//! streams in, so half-written markdown (an open code fence) renders sensibly too.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::theme::Theme;

struct Writer<'t> {
    theme: &'t Theme,
    lines: Vec<Line<'static>>,
    current: Vec<Span<'static>>,
    styles: Vec<Style>,
    lists: Vec<Option<u64>>,
    quote: usize,
    in_code: bool,
    item_start: bool,
    /// Links being written: the target and where their text starts in `current`.
    links: Vec<(String, usize)>,
    /// The table being read, if any.
    table: Option<Table>,
}

/// A table, collected cell by cell and drawn when it ends (column widths need every row).
#[derive(Default)]
struct Table {
    align: Vec<Alignment>,
    rows: Vec<Vec<String>>,
    /// Rows of the head (drawn bold, with a rule under them).
    head_rows: usize,
    in_head: bool,
}

/// Widest a table column gets before its cells wrap inside it.
const MAX_CELL: usize = 40;

impl Writer<'_> {
    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_default()
    }

    fn prefix(&self) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        for _ in 0..self.quote {
            spans.push(Span::styled("│ ", self.theme.dim));
        }
        spans
    }

    fn flush(&mut self) {
        if self.current.is_empty() {
            return;
        }
        let mut spans = self.prefix();
        spans.append(&mut self.current);
        self.lines.push(Line::from(spans));
    }

    fn blank(&mut self) {
        self.flush();
        if self.lines.last().is_some_and(|l| !l.spans.is_empty()) {
            self.lines.push(Line::default());
        }
    }

    fn text(&mut self, text: &str) {
        if let Some(table) = &mut self.table {
            if let Some(cell) = table.rows.last_mut().and_then(|r| r.last_mut()) {
                cell.push_str(text);
            }
            return;
        }
        if self.in_code {
            for (i, part) in text.split('\n').enumerate() {
                if i > 0 {
                    let mut spans = self.prefix();
                    spans.push(Span::styled("  ", self.theme.code));
                    spans.append(&mut self.current);
                    self.lines.push(Line::from(spans));
                }
                if !part.is_empty() {
                    self.current
                        .push(Span::styled(part.to_owned(), self.theme.code));
                }
            }
            return;
        }
        let style = self.style();
        self.current.push(Span::styled(text.to_owned(), style));
    }

    fn push_style(&mut self, f: impl FnOnce(Style) -> Style) {
        let next = f(self.style());
        self.styles.push(next);
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                if !self.item_start {
                    self.flush();
                }
            }
            Tag::Heading { level, .. } => {
                self.blank();
                let theme = self.theme;
                self.push_style(|_| theme.heading);
                let marks = match level {
                    HeadingLevel::H1 => "# ",
                    HeadingLevel::H2 => "## ",
                    _ => "### ",
                };
                self.current.push(Span::styled(marks, theme.heading));
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                self.in_code = true;
                if let CodeBlockKind::Fenced(lang) = kind
                    && !lang.is_empty()
                {
                    let mut spans = self.prefix();
                    spans.push(Span::styled(format!("  {lang}"), self.theme.dim));
                    self.lines.push(Line::from(spans));
                }
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                let depth = self.lists.len().saturating_sub(1);
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}. ");
                        *n += 1;
                        m
                    }
                    _ => "• ".to_owned(),
                };
                self.current
                    .push(Span::raw(format!("{}{marker}", "  ".repeat(depth))));
                self.item_start = true;
            }
            Tag::Emphasis => self.push_style(|s| s.add_modifier(Modifier::ITALIC)),
            Tag::Strong => self.push_style(|s| s.add_modifier(Modifier::BOLD)),
            Tag::Strikethrough => self.push_style(|s| s.add_modifier(Modifier::CROSSED_OUT)),
            Tag::Link { dest_url, .. } => {
                let theme = self.theme;
                self.links
                    .push((dest_url.into_string(), self.current.len()));
                self.push_style(|s| s.patch(theme.link));
            }
            Tag::Table(align) => {
                self.flush();
                self.table = Some(Table {
                    align,
                    ..Table::default()
                });
            }
            Tag::TableHead => {
                if let Some(t) = &mut self.table {
                    t.in_head = true;
                    t.rows.push(Vec::new());
                }
            }
            Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.rows.push(Vec::new());
                }
            }
            Tag::TableCell => {
                if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                    row.push(String::new());
                }
            }
            _ => {}
        }
    }

    /// Draws the finished table: columns padded to their widest cell (at most [`MAX_CELL`],
    /// longer cells wrap inside their column), aligned as the table says, a rule under the
    /// head.
    fn draw_table(&mut self, table: &Table) {
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return;
        }
        let width = |t: &str| Span::raw(t.to_owned()).width();
        let mut widths = vec![1usize; columns];
        for row in &table.rows {
            for (i, cell) in row.iter().enumerate() {
                widths[i] = widths[i].max(width(cell.trim()).min(MAX_CELL));
            }
        }
        for (r, row) in table.rows.iter().enumerate() {
            // Each cell as the rows it wraps to.
            let cells: Vec<Vec<String>> = (0..columns)
                .map(|i| {
                    let text = row.get(i).map_or("", |c| c.trim());
                    super::wrap::wrap(&Line::from(text.to_owned()), widths[i])
                        .iter()
                        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
                        .collect()
                })
                .collect();
            let height = cells.iter().map(Vec::len).max().unwrap_or(1);
            let head = r < table.head_rows;
            for h in 0..height {
                let mut spans = self.prefix();
                for (i, cell) in cells.iter().enumerate() {
                    if i > 0 {
                        spans.push(Span::styled(" │ ", self.theme.dim));
                    }
                    let text = cell.get(h).map_or("", String::as_str);
                    let pad = widths[i].saturating_sub(width(text));
                    let (left, right) = match table.align.get(i) {
                        Some(Alignment::Right) => (pad, 0),
                        Some(Alignment::Center) => (pad / 2, pad - pad / 2),
                        _ => (0, pad),
                    };
                    let style = if head {
                        self.theme.text.add_modifier(Modifier::BOLD)
                    } else {
                        self.theme.text
                    };
                    spans.push(Span::styled(
                        format!("{}{text}{}", " ".repeat(left), " ".repeat(right)),
                        style,
                    ));
                }
                self.lines.push(Line::from(spans));
            }
            if head && r + 1 == table.head_rows {
                let rule: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
                let mut spans = self.prefix();
                spans.push(Span::styled(rule.join("─┼─"), self.theme.dim));
                self.lines.push(Line::from(spans));
            }
        }
        self.lines.push(Line::default());
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.flush();
                if self.lists.is_empty() {
                    self.lines.push(Line::default());
                }
            }
            TagEnd::Heading(_) => {
                self.styles.pop();
                self.flush();
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if !self.current.is_empty() {
                    let mut spans = self.prefix();
                    spans.push(Span::styled("  ", self.theme.code));
                    spans.append(&mut self.current);
                    self.lines.push(Line::from(spans));
                }
                self.in_code = false;
                self.lines.push(Line::default());
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                if self.lists.is_empty() {
                    self.lines.push(Line::default());
                }
            }
            TagEnd::Item => {
                self.flush();
                self.item_start = false;
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link => {
                self.styles.pop();
                // The target after the text, unless the text is the target already.
                if let Some((url, start)) = self.links.pop() {
                    let text: String = self.current[start.min(self.current.len())..]
                        .iter()
                        .map(|s| s.content.as_ref())
                        .collect();
                    let bare = url.trim_start_matches("mailto:");
                    if !url.is_empty() && !url.starts_with('#') && text.trim() != bare {
                        self.current
                            .push(Span::styled(format!(" ({url})"), self.theme.dim));
                    }
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = &mut self.table {
                    t.in_head = false;
                    t.head_rows = t.rows.len();
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.draw_table(&table);
                }
            }
            _ => {}
        }
    }
}

/// Renders `text` as lines (no wrapping; the caller wraps to the width).
pub fn render(text: &str, theme: &Theme) -> Vec<Line<'static>> {
    let mut w = Writer {
        theme,
        lines: Vec::new(),
        current: Vec::new(),
        styles: vec![theme.text],
        lists: Vec::new(),
        quote: 0,
        in_code: false,
        item_start: false,
        links: Vec::new(),
        table: None,
    };
    let parser = Parser::new_ext(
        text,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS,
    );
    for event in parser {
        match event {
            Event::Start(tag) => {
                if !matches!(tag, Tag::Paragraph) {
                    w.item_start = w.item_start && matches!(tag, Tag::Emphasis | Tag::Strong);
                }
                w.start(tag);
            }
            Event::End(tag) => w.end(tag),
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => w.text(&t),
            Event::Code(t) => {
                if w.table.is_some() {
                    w.text(&t);
                } else {
                    let style = theme.inline_code;
                    w.current.push(Span::styled(t.into_string(), style));
                }
            }
            Event::SoftBreak => w.text(" "),
            Event::HardBreak => w.flush(),
            Event::Rule => {
                w.flush();
                w.lines
                    .push(Line::from(Span::styled("────────", theme.dim)));
            }
            Event::TaskListMarker(done) => w.text(if done { "[x] " } else { "[ ] " }),
            _ => {}
        }
    }
    w.flush();
    while w.lines.last().is_some_and(|l| l.spans.is_empty()) {
        w.lines.pop();
    }
    w.lines
}

/// Plain text of lines (tests and width checks).
pub fn plain(lines: &[Line<'_>]) -> Vec<String> {
    lines
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_common_markdown() {
        let theme = Theme::new(true);
        let text = "# Title\n\nSome *em* and **bold** and `code`.\n\n- one\n- two\n\n1. first\n2. second\n\n```rust\nfn main() {}\n```\n\n> quoted\n";
        let lines = plain(&render(text, &theme));
        assert_eq!(
            lines,
            vec![
                "# Title",
                "Some em and bold and code.",
                "",
                "• one",
                "• two",
                "",
                "1. first",
                "2. second",
                "",
                "  rust",
                "  fn main() {}",
                "",
                "│ quoted",
            ]
        );
    }

    #[test]
    fn half_written_code_fence_still_renders() {
        let theme = Theme::new(false);
        let lines = plain(&render("Look:\n\n```\nlet x = 1;\nlet y", &theme));
        assert_eq!(lines, vec!["Look:", "", "  let x = 1;", "  let y"]);
    }

    #[test]
    fn tables_are_drawn_with_aligned_columns() {
        let theme = Theme::new(false);
        let text = "| Name | Value | Notes |\n|------|------:|:-----:|\n| alpha | 1 | x |\n| beta | 22 | `y` |\n";
        assert_eq!(
            plain(&render(text, &theme)),
            vec![
                "Name  │ Value │ Notes",
                "──────┼───────┼──────",
                "alpha │     1 │   x  ",
                "beta  │    22 │   y  ",
            ]
        );
    }

    #[test]
    fn long_table_cells_wrap_inside_their_column() {
        let theme = Theme::new(false);
        let long = "word ".repeat(12);
        let text = format!("| a | b |\n|---|---|\n| {long} | z |\n");
        let lines = plain(&render(&text, &theme));
        // Head, rule, then the long cell over two rows; `z` on the first.
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[2].ends_with("│ z"), "{lines:?}");
        assert!(lines[3].trim_end().ends_with('│'), "{lines:?}");
        assert!(
            lines.iter().all(|l| l.chars().count() <= MAX_CELL + 4),
            "{lines:?}"
        );
    }

    #[test]
    fn links_show_their_target() {
        let theme = Theme::new(false);
        assert_eq!(
            plain(&render(
                "See [the docs](https://example.invalid/docs).",
                &theme
            )),
            vec!["See the docs (https://example.invalid/docs)."]
        );
        // A bare link is not repeated.
        assert_eq!(
            plain(&render("<https://example.invalid>", &theme)),
            vec!["https://example.invalid"]
        );
    }

    #[test]
    fn task_lists_show_their_boxes() {
        let theme = Theme::new(false);
        assert_eq!(
            plain(&render("- [x] done\n- [ ] todo\n", &theme)),
            vec!["• [x] done", "• [ ] todo"]
        );
    }
}
