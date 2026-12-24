//! Markdown to styled terminal lines (pulldown-cmark). Re-parsed on every frame while text
//! streams in, so half-written markdown (an open code fence) renders sensibly too.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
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
}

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
            Tag::Link { .. } => {
                let theme = self.theme;
                self.push_style(|s| s.patch(theme.link));
            }
            _ => {}
        }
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
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                self.styles.pop();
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
    };
    let parser = Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH);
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
                let style = theme.inline_code;
                w.current.push(Span::styled(t.into_string(), style));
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
}
