//! Drawing the [`App`]: transcript (markdown, tool calls with diffs), approval prompt, input
//! box and status line with the mode, model and token meter.

use manthan_agent_protocol::{ApprovalDetail, ApprovalPrompt, PermissionMode, TodoStatus};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block as Border, Borders, Clear, Paragraph};

use super::app::{App, Block, EditKind, ToolBlock};
use super::format::{meter, tokens};
use super::markdown;
use super::theme::Theme;
use super::wrap::wrap_all;

/// Most diff lines shown inline under a tool call.
const DIFF_LINES: usize = 40;
/// Most lines `/diff` shows.
const DIFF_PANEL_LINES: usize = 2000;
/// Most output lines shown under a tool call (the tail).
const OUTPUT_LINES: usize = 6;

/// Draws the whole UI.
pub fn draw(frame: &mut Frame<'_>, app: &App) {
    let theme = Theme::named(app.settings.theme, app.color);
    let area = frame.area();
    let width = area.width.saturating_sub(2).max(10) as usize;
    let input_lines = input_rows(app, &theme, width).len().clamp(1, 6);
    let max_prompt = area.height.saturating_mul(2) / 3;
    let prompt = prompt_lines(app, &theme, width, max_prompt.saturating_sub(2));
    let todos = if super::panes::todo_panel_open(app) {
        super::panes::todo_lines(&app.todos, &theme, width, todo_room(area.height))
    } else {
        Vec::new()
    };
    let todo_height = u16::try_from(todos.len())
        .unwrap_or(0)
        .min(u16::try_from(todo_room(area.height)).unwrap_or(0));
    let prompt_height = if prompt.is_empty() {
        0
    } else {
        u16::try_from(prompt.len() + 2)
            .unwrap_or(u16::MAX)
            .min(max_prompt)
    };
    let menu = menu_lines(app, &theme, width);
    let menu_height = u16::try_from(menu.len()).unwrap_or(0);
    let [
        body,
        todo_area,
        prompt_area,
        menu_area,
        input_area,
        status_area,
    ] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(todo_height),
        Constraint::Length(prompt_height),
        Constraint::Length(menu_height),
        Constraint::Length(u16::try_from(input_lines).unwrap_or(1) + 2),
        Constraint::Length(1),
    ])
    .areas(area);

    draw_transcript(frame, app, &theme, body);
    if todo_height > 0 {
        frame.render_widget(Clear, todo_area);
        frame.render_widget(
            Paragraph::new(todos).block(
                Border::default()
                    .borders(Borders::LEFT)
                    .border_style(theme.dim),
            ),
            todo_area,
        );
    }
    if prompt_height > 0 {
        let title = if app.trust_prompt.is_some() {
            " Trust this folder? ".to_owned()
        } else if let Some(a) = &app.approval {
            format!(" Allow {}? ", a.request.prompt.tool)
        } else if let Some(q) = app.questions.front() {
            super::panes::question_title(q, app.questions.len())
        } else if let Some(p) = &app.picker {
            format!(" {} ", p.title)
        } else {
            String::new()
        };
        frame.render_widget(Clear, prompt_area);
        frame.render_widget(
            Paragraph::new(prompt).block(
                Border::default()
                    .borders(Borders::ALL)
                    .border_style(theme.warning)
                    .title(Span::styled(title, theme.accent)),
            ),
            prompt_area,
        );
    }
    if menu_height > 0 {
        frame.render_widget(Clear, menu_area);
        frame.render_widget(Paragraph::new(menu), menu_area);
    }
    draw_input(frame, app, &theme, input_area);
    frame.render_widget(
        Paragraph::new(status_line(app, &theme, usize::from(status_area.width))),
        status_area,
    );
}

/// Lines the plan panel may take on a screen `height` rows high: what is left after the input
/// and a few transcript rows, at most the panel's own size.
fn todo_room(height: u16) -> usize {
    usize::from(height.saturating_sub(8)).min(super::panes::TODO_ROWS + 3)
}

/// The suggestions menu (empty when closed): one row per visible entry, the highlighted one
/// in the selection style, the value padded and the detail dimmed. A longer list scrolls with
/// the highlight (its height stays bounded) and a last row says which part is shown.
pub fn menu_lines(app: &App, theme: &Theme, width: usize) -> Vec<Line<'static>> {
    let Some(menu) = &app.menu else {
        return Vec::new();
    };
    let first = menu.first_visible();
    let shown = &menu.items[first..(first + super::suggest::VISIBLE).min(menu.items.len())];
    let pad = shown
        .iter()
        .map(|s| Span::raw(s.value.clone()).width())
        .max()
        .unwrap_or(0)
        .min(width / 2)
        + 2;
    let mut lines: Vec<Line<'static>> = shown
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let selected = first + i == menu.selected;
            let mark = if selected { "› " } else { "  " };
            let value = format!("{mark}{:<pad$}", s.value);
            let room = width.saturating_sub(Span::raw(value.clone()).width());
            let detail: String = s.detail.chars().take(room).collect();
            if selected {
                Line::from(vec![
                    Span::styled(value, theme.selected),
                    Span::styled(detail, theme.selected),
                ])
            } else {
                Line::from(vec![
                    Span::styled(value, theme.accent),
                    Span::styled(detail, theme.dim),
                ])
            }
        })
        .collect();
    if menu.items.len() > shown.len() {
        lines.push(Line::from(Span::styled(
            format!(
                "  {}-{} of {}  (↑↓ to scroll, or keep typing)",
                first + 1,
                first + shown.len(),
                menu.items.len()
            ),
            theme.dim,
        )));
    }
    lines
}

/// The transcript's blocks wrapped to the width they were last drawn at, one entry per block
/// in order. A frame renders (markdown, diffs, wrapping) only the blocks whose content or
/// look changed since the frame before, so a long session costs little per frame; a new
/// width or colour setting starts it afresh.
#[derive(Debug, Default)]
pub struct TranscriptCache {
    width: usize,
    color: bool,
    theme: manthan_agent_core::config::UiTheme,
    entries: Vec<CachedBlock>,
    /// Blocks rendered so far (not taken from the cache), for tests and measurements.
    rendered: u64,
}

#[derive(Debug)]
struct CachedBlock {
    /// Hash of the block and of the app state its drawing depends on.
    key: u64,
    /// Its rows at `width`.
    rows: Vec<Line<'static>>,
}

impl TranscriptCache {
    /// Blocks rendered so far rather than reused.
    pub fn rendered(&self) -> u64 {
        self.rendered
    }

    /// Brings the cache up to date with `app`'s blocks at `width`; returns the total row count.
    fn update(&mut self, app: &App, theme: &Theme, width: usize) -> usize {
        if self.width != width || self.color != app.color || self.theme != app.settings.theme {
            self.width = width;
            self.color = app.color;
            self.theme = app.settings.theme;
            self.entries.clear();
        }
        self.entries.truncate(app.blocks.len());
        let mut total = 0;
        for (i, block) in app.blocks.iter().enumerate() {
            let key = block_key(block, app);
            let fresh = self.entries.get(i).is_some_and(|c| c.key == key);
            if !fresh {
                let rows = wrap_all(&block_lines(block, app, theme), width);
                self.rendered += 1;
                let entry = CachedBlock { key, rows };
                if i < self.entries.len() {
                    self.entries[i] = entry;
                } else {
                    self.entries.push(entry);
                }
            }
            total += self.entries[i].rows.len();
        }
        total
    }

    /// Rows `start..end` of the whole transcript.
    fn rows(&self, start: usize, end: usize) -> Vec<Line<'static>> {
        let mut out = Vec::with_capacity(end - start);
        let mut offset = 0;
        for entry in &self.entries {
            let len = entry.rows.len();
            if offset + len > start && offset < end {
                let from = start.saturating_sub(offset);
                let to = (end - offset).min(len);
                out.extend_from_slice(&entry.rows[from..to]);
            }
            offset += len;
            if offset >= end {
                break;
            }
        }
        out
    }
}

/// What a block's drawing depends on: the block itself, whether thinking is shown open, and
/// for a tool call whether the open question shows its change.
fn block_key(block: &Block, app: &App) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    block.hash(&mut hasher);
    match block {
        Block::Reasoning { .. } | Block::Assistant { .. } => app.show_reasoning.hash(&mut hasher),
        Block::Tool(tool) => {
            diff_in_question(app, tool).hash(&mut hasher);
            ToolLook::of(app).hash(&mut hasher);
        }
        Block::Diff { .. } => app.settings.syntax_highlight.hash(&mut hasher),
        _ => {}
    }
    hasher.finish()
}

fn draw_transcript(frame: &mut Frame<'_>, app: &App, theme: &Theme, area: Rect) {
    let width = area.width.max(1) as usize;
    let height = area.height as usize;
    if app.blocks.is_empty() {
        let lines = vec![
            Line::from(vec![
                Span::styled("Manthan", theme.accent),
                Span::styled(format!("  {}", app.project), theme.dim),
            ]),
            Line::from(Span::styled(
                if app.starting {
                    "starting…"
                } else {
                    "Type a task and press Enter. /help lists commands and keys."
                },
                theme.dim,
            )),
        ];
        app.render_cache.borrow_mut().update(app, theme, width);
        let wrapped = wrap_all(&lines, width);
        let visible: Vec<Line<'static>> = wrapped.into_iter().take(height).collect();
        frame.render_widget(Paragraph::new(visible), area);
        return;
    }
    let mut cache = app.render_cache.borrow_mut();
    let total = cache.update(app, theme, width);
    let max_scroll = total.saturating_sub(height);
    let scroll = app.scroll.min(max_scroll);
    let end = total - scroll;
    let start = end.saturating_sub(height);
    frame.render_widget(Paragraph::new(cache.rows(start, end)), area);
}

/// The transcript lines of one block (unwrapped).
pub fn block_lines(block: &Block, app: &App, theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    match block {
        Block::User(text) => {
            for (i, l) in text.lines().enumerate() {
                let mark = if i == 0 { "› " } else { "  " };
                lines.push(Line::from(vec![
                    Span::styled(mark, theme.user),
                    Span::styled(l.to_owned(), theme.user),
                ]));
            }
            lines.push(Line::default());
        }
        Block::Assistant { text, .. } => {
            // Thinking left in the text as `<think>…</think>` (a session saved before the
            // provider split it out, or `think_tags = false`): shown as thinking, never as
            // raw tags in the answer.
            let (reasoning, answer) = manthan_providers::think::split_text(text);
            if let Some(reasoning) = reasoning {
                let closed = text.contains(manthan_providers::think::CLOSE);
                lines.extend(thinking_lines(
                    &reasoning,
                    None,
                    closed,
                    app.show_reasoning,
                    theme,
                ));
            }
            if !answer.trim().is_empty() {
                lines.extend(markdown::render(&answer, theme));
                lines.push(Line::default());
            }
        }
        Block::Reasoning {
            text, took, done, ..
        } => lines.extend(thinking_lines(
            text,
            *took,
            *done,
            app.show_reasoning,
            theme,
        )),
        Block::Tool(tool) => lines.extend(tool_lines(
            tool,
            theme,
            diff_in_question(app, tool),
            ToolLook::of(app),
        )),
        Block::Notice(text) => lines.push(Line::from(Span::styled(
            format!("  · {text}"),
            theme.notice,
        ))),
        Block::Warning(text) => {
            lines.push(Line::from(Span::styled(format!("! {text}"), theme.warning)));
        }
        Block::Error(text) => {
            lines.push(Line::from(Span::styled(format!("✗ {text}"), theme.error)));
        }
        Block::Diff {
            title,
            diff,
            footer,
        } => {
            lines.push(Line::from(Span::styled(title.clone(), theme.heading)));
            let colours = if app.settings.syntax_highlight {
                Colours::PerFile
            } else {
                Colours::Off
            };
            lines.extend(diff_lines_in(diff, theme, DIFF_PANEL_LINES, "  ", colours));
            for l in footer {
                lines.push(Line::from(Span::raw(format!("  {l}"))));
            }
            lines.push(Line::default());
        }
        Block::Panel { title, lines: body } => {
            lines.push(Line::from(Span::styled(title.clone(), theme.heading)));
            for l in body {
                lines.push(Line::from(Span::raw(format!("  {l}"))));
            }
            lines.push(Line::default());
        }
    }
    lines
}

/// Whether the open approval question shows `tool`'s change: then the question has the diff
/// (all of it, scrollable, against the file as it is) and the tool block leaves it out, so it
/// is not on screen twice. Once answered, the block shows it again.
pub fn diff_in_question(app: &App, tool: &ToolBlock) -> bool {
    app.approval.as_ref().is_some_and(|a| {
        a.request.call_id.0 == tool.call_id
            && matches!(a.request.prompt.detail, ApprovalDetail::FileChange { .. })
    })
}

/// How tool calls are drawn: syntax colours in diffs, output folded, and folded output shown
/// (Ctrl+O).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ToolLook {
    /// `ui.syntax_highlight`.
    pub highlight: bool,
    /// `ui.collapse_tool_output`.
    pub collapse: bool,
    /// Ctrl+O opened folded output.
    pub expanded: bool,
}

impl ToolLook {
    /// The look `app`'s settings ask for.
    pub fn of(app: &App) -> Self {
        Self {
            highlight: app.settings.syntax_highlight,
            collapse: app.settings.collapse_tool_output,
            expanded: app.settings.collapse_tool_output && app.show_reasoning,
        }
    }
}

/// Most output lines an opened folded output shows (the tail).
const EXPANDED_OUTPUT_LINES: usize = 200;

/// Syntax colours for a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colours {
    /// Added and removed colours only.
    Off,
    /// Code coloured as this language.
    Lang(super::highlight::Lang),
    /// The language of each file, from its `+++ b/path` header.
    PerFile,
}

fn tool_lines(
    tool: &ToolBlock,
    theme: &Theme,
    diff_in_question: bool,
    look: ToolLook,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let (mark, style) = if !tool.done {
        ("◌ ", theme.tool)
    } else if tool.is_error {
        ("✗ ", theme.error)
    } else {
        ("● ", theme.tool)
    };
    lines.push(Line::from(vec![
        Span::styled(mark, style),
        Span::styled(tool.summary.clone(), theme.tool),
    ]));
    if let Some(diff) = &tool.diff {
        if diff_in_question {
            lines.push(Line::from(Span::styled(
                "  │ the change is shown in the question below",
                theme.dim,
            )));
        } else {
            let colours = match (look.highlight, tool.lang) {
                (true, Some(lang)) => Colours::Lang(lang),
                (true, None) => Colours::PerFile,
                (false, _) => Colours::Off,
            };
            lines.extend(diff_lines_in(diff, theme, DIFF_LINES, "  ", colours));
        }
    }
    let output = tool.output.trim_end();
    if !output.is_empty() && tool.tool != "edit" && tool.tool != "write" {
        let all: Vec<&str> = output.lines().collect();
        if look.collapse && !look.expanded && tool.done && !tool.is_error {
            lines.push(Line::from(vec![
                Span::styled(
                    format!(
                        "  ▸ {} line{} of output",
                        all.len(),
                        if all.len() == 1 { "" } else { "s" }
                    ),
                    theme.dim,
                ),
                Span::styled("  (Ctrl+O to show)", theme.reasoning),
            ]));
            lines.push(Line::default());
            return lines;
        }
        let keep = if look.expanded {
            EXPANDED_OUTPUT_LINES
        } else {
            OUTPUT_LINES
        };
        let skip = all.len().saturating_sub(keep);
        if skip > 0 {
            lines.push(Line::from(Span::styled(
                format!("  │ … {skip} more lines"),
                theme.dim,
            )));
        }
        let style = if tool.is_error {
            theme.error
        } else {
            theme.dim
        };
        for l in &all[skip..] {
            lines.push(Line::from(Span::styled(format!("  │ {l}"), style)));
        }
    } else if tool.is_error && !output.is_empty() {
        for l in output.lines().take(OUTPUT_LINES) {
            lines.push(Line::from(Span::styled(format!("  │ {l}"), theme.error)));
        }
    }
    lines.push(Line::default());
    lines
}

/// A unified diff, coloured per line, at most `max` lines.
pub fn diff_lines(diff: &str, theme: &Theme, max: usize, indent: &str) -> Vec<Line<'static>> {
    diff_lines_in(diff, theme, max, indent, Colours::Off)
}

/// A unified diff, coloured per line and, with `colours`, the code in it by its language.
pub fn diff_lines_in(
    diff: &str,
    theme: &Theme,
    max: usize,
    indent: &str,
    colours: Colours,
) -> Vec<Line<'static>> {
    let all: Vec<&str> = diff.lines().collect();
    let mut lang = match colours {
        Colours::Lang(l) => Some(l),
        Colours::PerFile => super::highlight::lang_of_diff(diff),
        Colours::Off => None,
    };
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(all.len().min(max));
    for l in all.iter().take(max) {
        if colours == Colours::PerFile
            && let Some(path) = l.strip_prefix("+++ ")
        {
            let path = path.strip_prefix("b/").unwrap_or(path);
            lang = super::highlight::lang_for(path);
        }
        let header = l.starts_with("+++")
            || l.starts_with("---")
            || l.starts_with("diff ")
            || l.starts_with("index ");
        let style = if header {
            theme.dim
        } else if l.starts_with('+') {
            theme.added
        } else if l.starts_with('-') {
            theme.removed
        } else if l.starts_with("@@") {
            theme.hunk
        } else {
            theme.dim
        };
        let code_line = !header && !l.starts_with("@@") && !l.starts_with('\\');
        match lang {
            Some(lang) if code_line && !l.is_empty() => {
                let (sign, code) = l.split_at(1);
                // Context lines keep the plain text colour so the code reads; changed lines
                // keep their diff colour on plain text.
                let base = if sign == " " { theme.text } else { style };
                let mut spans = vec![Span::styled(format!("{indent}{sign}"), style)];
                spans.extend(super::highlight::spans(code, lang, theme, base));
                lines.push(Line::from(spans));
            }
            _ => lines.push(Line::from(Span::styled(format!("{indent}{l}"), style))),
        }
    }
    if all.len() > max {
        lines.push(Line::from(Span::styled(
            format!("{indent}… {} more diff lines", all.len() - max),
            theme.dim,
        )));
    }
    lines
}

/// What the approval prompt says about [a] when the project's settings are not trusted.
pub const UNTRUSTED_ALWAYS_WARNING: &str =
    "This folder isn't trusted, so 'always in this project' will last for this session only.";

/// The lines of the approval or trust prompt (empty when none is open).
/// `max_height` is the number of lines the box can show; a taller approval prompt is shown
/// as a scrolled window with a line that says how much is hidden.
#[allow(clippy::too_many_lines)] // trust prompt, one arm per approval detail, keys
pub fn prompt_lines(app: &App, theme: &Theme, width: usize, max_height: u16) -> Vec<Line<'static>> {
    if let Some(root) = &app.trust_prompt {
        let text = [
            format!(
                "{} has its own Manthan settings (.manthan/settings*.json).",
                root.display()
            ),
            "Trusted settings may allow commands and edits without asking.".to_owned(),
            "Untrusted settings can only tighten: deny/ask rules and plan mode.".to_owned(),
        ];
        let mut lines: Vec<Line<'static>> =
            text.into_iter().map(|t| Line::from(Span::raw(t))).collect();
        lines.push(Line::from(vec![
            Span::styled("[y]", theme.accent),
            Span::raw("\u{a0}trust   "),
            Span::styled("[n]", theme.accent),
            Span::raw("\u{a0}don't trust"),
        ]));
        return wrap_all(&lines, width);
    }
    let Some(approval) = &app.approval else {
        if let Some(q) = app.questions.front() {
            let lines = super::panes::question_lines(q, theme, width);
            let room = usize::from(max_height);
            if lines.len() <= room {
                return lines;
            }
            // The keys stay; the question is cut from the top.
            return lines[lines.len() - room..].to_vec();
        }
        if let Some(p) = &app.picker {
            return super::panes::picker_lines(p, theme, width);
        }
        return Vec::new();
    };
    let prompt = &approval.request.prompt;
    let shown = shown_once(prompt);
    let mut lines = Vec::new();
    if shown.summary {
        lines.push(Line::from(Span::styled(prompt.summary.clone(), theme.tool)));
    }
    if shown.reason {
        lines.push(Line::from(Span::styled(prompt.reason.clone(), theme.dim)));
    }
    match &prompt.detail {
        ApprovalDetail::Command { command, cwd } => {
            for (i, l) in command.lines().enumerate() {
                let mark = if i == 0 { "$ " } else { "  " };
                lines.push(Line::from(Span::styled(format!("{mark}{l}"), theme.code)));
            }
            lines.push(Line::from(Span::styled(
                format!("in {}", cwd.display()),
                theme.dim,
            )));
        }
        ApprovalDetail::FileChange { path, diff } => {
            if shown.path {
                lines.push(Line::from(Span::raw(path.display().to_string())));
            }
            let colours = match super::highlight::lang_for(&path.to_string_lossy()) {
                Some(lang) if app.settings.syntax_highlight => Colours::Lang(lang),
                _ => Colours::Off,
            };
            lines.extend(diff_lines_in(diff, theme, usize::MAX, "", colours));
        }
        ApprovalDetail::Fetch { url } => {
            lines.push(Line::from(vec![
                Span::raw("URL: "),
                Span::styled(url.clone(), theme.link),
            ]));
        }
        ApprovalDetail::Input { input } => {
            let text = serde_json::to_string_pretty(input).unwrap_or_default();
            for l in text.lines() {
                lines.push(Line::from(Span::styled(l.to_owned(), theme.code)));
            }
        }
        _ => {}
    }
    let body = wrap_all(&lines, width);
    let mut lines = Vec::new();
    if let Some((kind, buffer)) = &approval.editing {
        let label = match kind {
            EditKind::Command => "command: ",
            EditKind::Json => "input JSON: ",
            EditKind::Note => "note for the model: ",
        };
        lines.push(Line::from(vec![
            Span::styled(label, theme.accent),
            Span::raw(buffer.clone()),
            Span::styled("▏", theme.accent),
        ]));
        lines.push(Line::from(Span::styled(
            "Enter to send, Esc to go back",
            theme.dim,
        )));
    } else {
        let rule = prompt.suggested_rules.join(", ");
        // A key and its word are joined by a no-break space so a wrap never parts them.
        let mut keys = vec![Span::styled("[y]", theme.accent), Span::raw("\u{a0}once  ")];
        if !rule.is_empty() {
            keys.extend([
                Span::styled("[s]", theme.accent),
                Span::raw(format!("\u{a0}session ({rule})  ")),
                Span::styled("[a]", theme.accent),
                Span::raw("\u{a0}always in project  "),
            ]);
        }
        if !rule.is_empty() && app.always_session_only {
            lines.push(Line::from(Span::styled(
                UNTRUSTED_ALWAYS_WARNING,
                theme.warning,
            )));
        }
        keys.extend([
            Span::styled("[n]", theme.accent),
            Span::raw("\u{a0}deny  "),
            Span::styled("[d]", theme.accent),
            Span::raw("\u{a0}deny with note  "),
            Span::styled("[e]", theme.accent),
            Span::raw("\u{a0}edit"),
        ]);
        lines.push(Line::from(keys));
        if let Some(hint) = &approval.hint {
            lines.push(Line::from(Span::styled(hint.clone(), theme.dim)));
        }
    }
    if let Some(error) = &approval.error {
        lines.push(Line::from(Span::styled(error.clone(), theme.error)));
    }
    let footer = wrap_all(&lines, width);
    fit_prompt(
        body,
        footer,
        usize::from(max_height),
        approval.scroll,
        theme,
    )
}

/// Which parts of an approval prompt to draw, so the path or command appears once: the
/// summary, the reason and the detail often all name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShownOnce {
    /// The summary line ("Edit src/main.rs"). Left out for a command, whose `$ ...` lines
    /// show it.
    pub summary: bool,
    /// The reason, unless it only restates the tool and its target ("edit changes x.rs").
    pub reason: bool,
    /// The bare path above a diff, unless the summary already names it.
    pub path: bool,
}

/// Decides [`ShownOnce`] for `prompt`.
pub fn shown_once(prompt: &ApprovalPrompt) -> ShownOnce {
    let mut targets = Vec::new();
    let mut summary = true;
    let mut path = true;
    match &prompt.detail {
        ApprovalDetail::Command { command, .. } => {
            summary = !prompt.summary.contains(command.as_str());
            targets.push(command.clone());
        }
        ApprovalDetail::FileChange { path: p, .. } => {
            let text = p.display().to_string();
            path = !prompt.summary.contains(&text);
            targets.push(text);
        }
        ApprovalDetail::Fetch { url } => targets.push(url.clone()),
        _ => {}
    }
    let reason = !prompt.reason.is_empty() && adds_to(&prompt.reason, &prompt.tool, &targets);
    ShownOnce {
        summary,
        reason,
        path,
    }
}

/// Whether `reason` says more than the tool and the targets: what is left once they, quoted
/// parts of them, and the verbs of the plain reasons ("runs", "changes", "needs approval")
/// are taken out.
fn adds_to(reason: &str, tool: &str, targets: &[String]) -> bool {
    reason.split("; ").any(|part| {
        let mut rest = String::new();
        // Even pieces are outside backticks, odd ones inside.
        let mut inside = false;
        for piece in part.split('`') {
            if !(inside && targets.iter().any(|t| t.contains(piece))) {
                rest.push_str(piece);
            }
            inside = !inside;
        }
        for t in targets.iter().map(String::as_str).chain([tool]) {
            if !t.is_empty() {
                rest = rest.replace(t, " ");
            }
        }
        rest.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .any(|w| {
                !(w.eq_ignore_ascii_case(tool)
                    || ["runs", "changes", "needs", "approval"].contains(&w))
            })
    })
}

/// The approval prompt in `room` lines: all of it when it fits, else a window on `body` from
/// line `scroll`, a line saying what is hidden, and `footer` (the keys), which always stays.
/// Nothing is cut off without saying so.
fn fit_prompt(
    body: Vec<Line<'static>>,
    footer: Vec<Line<'static>>,
    room: usize,
    scroll: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    if body.len() + footer.len() <= room {
        return body.into_iter().chain(footer).collect();
    }
    let window = room.saturating_sub(footer.len() + 1).max(1);
    let last_start = body.len().saturating_sub(window);
    let start = scroll.min(last_start);
    let end = (start + window).min(body.len());
    let mut out: Vec<Line<'static>> = body[start..end].to_vec();
    out.push(Line::from(Span::styled(
        format!(
            "lines {}-{} of {}: {} more lines (Up/Down, PgUp/PgDn to scroll)",
            start + 1,
            end,
            body.len(),
            body.len() - (end - start)
        ),
        theme.warning,
    )));
    out.extend(footer);
    out
}

fn input_lines(app: &App, theme: &Theme) -> Vec<Line<'static>> {
    if app.input.is_empty() {
        let hint = if !app.questions.is_empty() {
            "answer the question above; Esc declines"
        } else if app.picker.is_some() {
            "choose above (Up/Down, Enter); Esc closes"
        } else if app.running {
            if app.approval.is_some() {
                "answer the question above (y, n, …); Esc denies and stops the turn"
            } else {
                "working… Esc to interrupt, Enter adds to the turn"
            }
        } else {
            "Ask Manthan to do something  (/ commands, @ files, ! shell, /help)"
        };
        return vec![Line::from(Span::styled(hint, theme.dim))];
    }
    app.input
        .split('\n')
        .map(|l| Line::from(Span::raw(l.to_owned())))
        .collect()
}

/// The input box's rows at `width`: the text wrapped by character, so the cursor lines up.
fn input_rows(app: &App, theme: &Theme, width: usize) -> Vec<Line<'static>> {
    if app.input.is_empty() {
        return wrap_all(&input_lines(app, theme), width);
    }
    input_lines(app, theme)
        .iter()
        .flat_map(|l| super::wrap::wrap_chars(l, width))
        .collect()
}

fn draw_input(frame: &mut Frame<'_>, app: &App, theme: &Theme, area: Rect) {
    let width = area.width.saturating_sub(2).max(1) as usize;
    let lines = input_rows(app, theme, width);
    let inner_height = area.height.saturating_sub(2) as usize;
    let skip = lines.len().saturating_sub(inner_height);
    let shell = app.settings.shell_mode && app.search.is_none() && app.input.starts_with('!');
    let border_style = if shell {
        theme.warning
    } else if app.running {
        theme.dim
    } else {
        theme.accent
    };
    let mut border = Border::default()
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_style(border_style);
    if let Some(search) = &app.search {
        let found = if search.found.is_some() || search.query.is_empty() {
            ""
        } else {
            "  (no match)"
        };
        border = border.title(Span::styled(
            format!(" reverse search: {}{found} ", search.query),
            theme.accent,
        ));
    } else if shell {
        border = border.title(Span::styled(" shell command ", theme.warning));
    } else if let Some(label) = app.vim.as_ref().and_then(super::vim::Vim::label) {
        border = border.title(Span::styled(format!(" {label} "), theme.accent));
    }
    frame.render_widget(
        Paragraph::new(lines[skip..].to_vec()).block(border),
        Rect {
            x: area.x + 1,
            width: area.width.saturating_sub(1),
            ..area
        },
    );
    if app.approval.is_none()
        && app.trust_prompt.is_none()
        && app.questions.is_empty()
        && app.picker.is_none()
    {
        let before: String = app.input.chars().take(app.cursor).collect();
        let (row, col) = super::wrap::cursor_at(&before, width);
        let row = row.saturating_sub(skip);
        let y = area.y + 1 + u16::try_from(row).unwrap_or(0);
        let x = area.x + 1 + u16::try_from(col).unwrap_or(0);
        if y < area.y + area.height.saturating_sub(1) {
            frame.set_cursor_position(Position { x, y });
        }
    }
}

/// The status line in `width` columns: mode, model, token meter, turn tokens, plan progress,
/// state and a key hint. What does not fit is left out, least needed first (the plan, the
/// turn's tokens, the meter, the hint), and the model name is shortened last, so the line is
/// never cut in the middle of a word.
#[allow(clippy::too_many_lines)] // one part after another, then the fitting
pub fn status_line(app: &App, theme: &Theme, width: usize) -> Line<'static> {
    let mode_style = match app.mode {
        PermissionMode::Plan => theme.hunk,
        PermissionMode::Default => theme.dim,
        PermissionMode::AcceptEdits => theme.added,
        PermissionMode::Bypass => theme.error,
        PermissionMode::Auto => theme.warning,
    };
    let mode = super::app::mode_name(app.mode);
    let head = vec![Span::styled(
        format!(" {mode} "),
        mode_style.patch(Style::default().reversed()),
    )];
    let cycle = if app.settings.mode_cycle {
        Some(Span::styled(" (shift+tab) ", theme.dim))
    } else {
        None
    };
    let model = app
        .model
        .as_ref()
        .map_or_else(|| "no model".to_owned(), crate::config::model_label);
    let meter_part = app.context.as_ref().map(|context| {
        let percent = super::format::percent(context);
        let style = if percent >= 85 {
            theme.error
        } else if percent >= 60 {
            theme.warning
        } else {
            theme.dim
        };
        Span::styled(format!("  {}", meter(context)), style)
    });
    let used = app.turn_usage.input_tokens + app.turn_usage.output_tokens;
    let turn = (used > 0).then(|| {
        Span::styled(
            format!(
                "  turn ↑{} ↓{}",
                tokens(app.turn_usage.input_tokens),
                tokens(app.turn_usage.output_tokens)
            ),
            theme.dim,
        )
    });
    let plan = (!app.todos.is_empty()).then(|| {
        let done = app
            .todos
            .iter()
            .filter(|t| t.status == TodoStatus::Completed)
            .count();
        Span::styled(format!("  plan {done}/{}", app.todos.len()), theme.dim)
    });
    let branch = app
        .status
        .branch
        .as_ref()
        .map(|b| Span::styled(format!("  ⎇ {b}"), theme.dim));
    let quota = app
        .status
        .quota
        .as_ref()
        .map(|q| Span::styled(format!("  {q}"), theme.dim));
    let state = if app.approval.is_some() || !app.questions.is_empty() {
        Some(Span::styled("  waiting for your answer", theme.warning))
    } else if app.running {
        Some(Span::styled("  working… (esc)", theme.warning))
    } else if app.starting {
        Some(Span::styled("  starting…", theme.dim))
    } else {
        None
    };
    let hint = if let Some(notice) = &app.status_notice {
        Some(Span::styled(format!("  {notice}"), theme.warning))
    } else if app.search.is_some() {
        Some(Span::styled(
            "  ctrl+r older · enter keep · esc cancel",
            theme.dim,
        ))
    } else if app.menu.is_some() {
        Some(Span::styled(
            "  ↑↓ choose · tab complete · enter pick · esc close",
            theme.dim,
        ))
    } else if app.settings.shell_mode && app.input.starts_with('!') {
        Some(Span::styled(
            "  runs in your shell, with the agent's permission rules",
            theme.dim,
        ))
    } else if app.input.contains('\n') {
        Some(Span::styled(
            "  enter send · shift+enter new line",
            theme.dim,
        ))
    } else {
        None
    };
    let w = |spans: &[Option<Span<'static>>]| -> usize {
        spans.iter().flatten().map(Span::width).sum()
    };
    // Parts in drawing order; the ones dropped first come first in `drop_order`.
    // The status line command's line takes the place of the model, meter, tokens, plan,
    // branch and quota; the mode, the state and the key hint stay.
    let custom = app.status.line.as_ref().map(|l| Span::raw(format!(" {l}")));
    let replaced = custom.is_some();
    let mut parts: Vec<Option<Span<'static>>> = if replaced {
        vec![
            cycle, custom, None, None, None, state, hint, None, None, None,
        ]
    } else {
        vec![
            cycle,
            Some(Span::raw(model)),
            meter_part,
            turn,
            plan,
            state,
            hint,
            branch,
            quota,
            app.output_style
                .as_ref()
                .map(|st| Span::styled(format!("  style {st}"), theme.dim)),
        ]
    };
    let fixed = head.iter().map(Span::width).sum::<usize>();
    // Index into `parts`: the output style, the quota, the branch, the plan, the turn's tokens, the meter, then
    // the key hint (it is about what the user is doing right now), then the shift+tab
    // reminder. A notice such as "press Ctrl+C again to quit" stays.
    for index in [9, 8, 7, 4, 3, 2, 6, 0] {
        if fixed + w(&parts) <= width {
            break;
        }
        if index == 6 && app.status_notice.is_some() {
            continue;
        }
        parts[index] = None;
    }
    let mut spans = head;
    let over = (fixed + w(&parts)).saturating_sub(width);
    // Drawn with the branch and the quota after the model.
    for i in [0, 1, 9, 7, 8, 2, 3, 4, 5, 6] {
        let Some(mut part) = parts[i].take() else {
            continue;
        };
        if i == 1 && over > 0 {
            // The model name, shortened with an ellipsis.
            let keep = part.width().saturating_sub(over + 1);
            let short: String = part.content.chars().take(keep).collect();
            part = Span::raw(format!("{short}…"));
        }
        spans.push(part);
    }
    Line::from(spans)
}

/// Lines kept on screen while the model is still thinking (the latest ones).
const THINKING_TAIL: usize = 6;

/// A thinking block: the latest lines while it streams, then one "Thought for N s" line that
/// Ctrl+O opens to the full text.
fn thinking_lines(
    text: &str,
    took: Option<std::time::Duration>,
    done: bool,
    open: bool,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let body: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if done && body.is_empty() {
        return lines;
    }
    if !done {
        lines.push(Line::from(Span::styled("✻ Thinking…", theme.notice)));
        let skip = body.len().saturating_sub(THINKING_TAIL);
        for l in &body[skip..] {
            lines.push(Line::from(Span::styled(format!("  {l}"), theme.reasoning)));
        }
        lines.push(Line::default());
        return lines;
    }
    let label = match took {
        Some(d) if d.as_secs() >= 1 => format!("Thought for {}s", d.as_secs()),
        Some(_) => "Thought for under a second".to_owned(),
        None => "Thought".to_owned(),
    };
    if open {
        lines.push(Line::from(Span::styled(format!("▾ {label}"), theme.notice)));
        for l in &body {
            lines.push(Line::from(Span::styled(format!("  {l}"), theme.reasoning)));
        }
        lines.push(Line::default());
    } else {
        lines.push(Line::from(vec![
            Span::styled(format!("▸ {label}"), theme.notice),
            Span::styled("  (Ctrl+O to show)", theme.reasoning),
        ]));
    }
    lines
}

#[cfg(test)]
mod tests {
    use manthan_agent_protocol::{PermissionTarget, ToolKind};

    use std::time::Duration;

    use super::*;

    fn prompt(tool: &str, summary: &str, reason: &str, detail: ApprovalDetail) -> ApprovalPrompt {
        ApprovalPrompt {
            tool: tool.into(),
            kind: ToolKind::Edit,
            target: PermissionTarget::None,
            summary: summary.into(),
            reason: reason.into(),
            detail,
            suggested_rules: Vec::new(),
        }
    }

    fn edit(path: &str) -> ApprovalDetail {
        ApprovalDetail::FileChange {
            path: path.into(),
            diff: String::new(),
        }
    }

    fn command(text: &str) -> ApprovalDetail {
        ApprovalDetail::Command {
            command: text.into(),
            cwd: "/w".into(),
        }
    }

    /// The approval box names the path or command once: the summary, the plain reason and
    /// the detail used to repeat it three times.
    #[test]
    fn approval_prompt_shows_the_target_once() {
        let p = prompt(
            "edit",
            "Edit /w/stats.py",
            "edit changes /w/stats.py",
            edit("/w/stats.py"),
        );
        assert_eq!(
            shown_once(&p),
            ShownOnce {
                summary: true,
                reason: false,
                path: false
            }
        );
        let c = "python3 -m unittest test_stats.py";
        let p = prompt(
            "bash",
            &format!("Run `{c}`"),
            &format!("runs `{c}`"),
            command(c),
        );
        assert_eq!(
            shown_once(&p),
            ShownOnce {
                summary: false,
                reason: false,
                path: true
            }
        );
        // Compound commands: the reason quotes parts of the command, which are shown.
        let c = "cargo build && cargo test";
        let p = prompt(
            "bash",
            &format!("Run `{c}`"),
            "runs `cargo build`; runs `cargo test`",
            command(c),
        );
        assert!(!shown_once(&p).reason);
    }

    /// A reason that says more than the target is kept.
    #[test]
    fn approval_prompt_keeps_reasons_that_add_something() {
        for reason in [
            "edit changes /x/a.py, outside the project",
            "/x/a.py is outside the project",
            "edit changes /w/.git/config, which can change settings or run code later",
            "Edit(/w/a.py) matches the ask rule Edit(**) in user settings",
        ] {
            let p = prompt("edit", "Edit /w/a.py", reason, edit("/w/a.py"));
            assert!(shown_once(&p).reason, "{reason}");
        }
        let p = prompt(
            "mcp_x",
            "Use mcp_x",
            "mcp_x needs approval",
            ApprovalDetail::Input {
                input: serde_json::json!({}),
            },
        );
        assert!(!shown_once(&p).reason);
        assert!(shown_once(&p).summary);
    }

    #[test]
    fn thinking_streams_then_folds() {
        let theme = Theme::new(false);
        let text = (1..=9)
            .map(|n| format!("step {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let live: Vec<String> = thinking_lines(&text, None, false, false, &theme)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(live[0], "✻ Thinking…");
        assert_eq!(live[1], "  step 4");
        assert_eq!(live.len(), 1 + THINKING_TAIL + 1);
        let folded = thinking_lines(&text, Some(Duration::from_secs(6)), true, false, &theme);
        assert_eq!(folded.len(), 1);
        assert_eq!(folded[0].to_string(), "▸ Thought for 6s  (Ctrl+O to show)");
        let open = thinking_lines(&text, Some(Duration::from_secs(6)), true, true, &theme);
        assert_eq!(open[0].to_string(), "▾ Thought for 6s");
        assert_eq!(open.len(), 1 + 9 + 1);
        assert_eq!(thinking_lines("  \n", None, true, true, &theme).len(), 0);
    }
}
