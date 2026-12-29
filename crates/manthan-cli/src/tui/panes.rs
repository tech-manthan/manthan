//! Drawing the boxes the terminal features add: a question from the agent, the rewind and
//! resume pickers, and the plan panel (`ui.todo_panel`).

use manthan_agent_protocol::{TodoItem, TodoStatus};
use ratatui::text::{Line, Span};

use super::app::App;
use super::picker::{Picker, VISIBLE};
use super::question::{self, LineKind, Question};
use super::theme::Theme;
use super::wrap::wrap_all;

/// The question box's title.
pub fn question_title(q: &Question, queued: usize) -> String {
    let more = if queued > 1 {
        format!(" (1 of {queued})")
    } else {
        String::new()
    };
    format!(" {}{more} ", q.asker())
}

/// The question box's lines at `width`.
pub fn question_lines(q: &Question, theme: &Theme, width: usize) -> Vec<Line<'static>> {
    let lines: Vec<Line<'static>> = question::lines(q)
        .into_iter()
        .map(|(kind, text)| {
            let style = match kind {
                LineKind::Message | LineKind::Choice => theme.text,
                LineKind::Field => theme.heading,
                LineKind::Selected => theme.selected,
                LineKind::Input => theme.accent,
                LineKind::Keys => theme.dim,
                LineKind::Hint => theme.warning,
            };
            if kind == LineKind::Input {
                return Line::from(vec![
                    Span::styled(text, style),
                    Span::styled("▏", theme.accent),
                ]);
            }
            Line::from(Span::styled(text, style))
        })
        .collect();
    wrap_all(&lines, width)
}

/// The picker's lines: the visible rows (the highlighted one marked), how many more, keys.
pub fn picker_lines(p: &Picker, theme: &Theme, width: usize) -> Vec<Line<'static>> {
    let first = p.first_visible();
    let mut lines = Vec::new();
    let label_width = p
        .rows
        .iter()
        .map(|r| r.label.chars().count())
        .max()
        .unwrap_or(0)
        .min(width.saturating_sub(24).max(10));
    for (i, row) in p.rows.iter().enumerate().skip(first).take(VISIBLE) {
        let selected = i == p.selected;
        let mark = if selected { "› " } else { "  " };
        let mut label: String = row.label.chars().take(label_width).collect();
        if row.label.chars().count() > label_width {
            label.pop();
            label.push('…');
        }
        let pad = label_width.saturating_sub(label.chars().count());
        let (style, detail_style) = if selected {
            (theme.selected, theme.selected)
        } else {
            (theme.text, theme.dim)
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{mark}{label}{}", " ".repeat(pad)), style),
            Span::styled(format!("  {}", row.detail), detail_style),
        ]));
    }
    let hidden = p.rows.len().saturating_sub(VISIBLE);
    if hidden > 0 {
        lines.push(Line::from(Span::styled(
            format!(
                "  {}-{} of {}",
                first + 1,
                (first + VISIBLE).min(p.rows.len()),
                p.rows.len()
            ),
            theme.dim,
        )));
    }
    lines.push(Line::from(Span::styled(p.keys(), theme.dim)));
    lines
}

/// Whether the plan panel is shown.
pub fn todo_panel_open(app: &App) -> bool {
    app.settings.todo_panel && !app.todos_hidden && !app.todos.is_empty()
}

/// Most plan rows shown (the panel shows the ones around the item in progress).
pub const TODO_ROWS: usize = 8;

/// The plan panel's lines in at most `room` lines: the heading, one row per item with its
/// state (at most [`TODO_ROWS`]), and how many are left out above and below.
pub fn todo_lines(
    todos: &[TodoItem],
    theme: &Theme,
    width: usize,
    room: usize,
) -> Vec<Line<'static>> {
    let rows = TODO_ROWS.min(room.saturating_sub(3)).max(1);
    let done = todos
        .iter()
        .filter(|t| t.status == TodoStatus::Completed)
        .count();
    let current = todos
        .iter()
        .position(|t| t.status == TodoStatus::InProgress)
        .or_else(|| todos.iter().position(|t| t.status == TodoStatus::Pending))
        .unwrap_or(0);
    let start = current
        .saturating_sub(rows / 2)
        .min(todos.len().saturating_sub(rows));
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("Plan {done}/{}", todos.len()), theme.heading),
        Span::styled("  (Ctrl+T hides)", theme.dim),
    ])];
    if start > 0 {
        lines.push(Line::from(Span::styled(
            format!("  … {start} earlier"),
            theme.dim,
        )));
    }
    for t in todos.iter().skip(start).take(rows) {
        let (mark, style) = match t.status {
            TodoStatus::Completed => ("✔", theme.dim.crossed_out()),
            TodoStatus::InProgress => ("▶", theme.accent),
            TodoStatus::Pending => ("○", theme.text),
        };
        lines.push(Line::from(vec![
            Span::styled(format!("  {mark} "), style),
            Span::styled(t.content.clone(), style),
        ]));
    }
    let after = todos.len().saturating_sub(start + rows);
    if after > 0 {
        lines.push(Line::from(Span::styled(
            format!("  … {after} more"),
            theme.dim,
        )));
    }
    wrap_all(&lines, width)
}
