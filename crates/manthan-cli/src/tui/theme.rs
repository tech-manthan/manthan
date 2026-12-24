//! Colours. With colour off (`ui.color = false` or `NO_COLOR`) only bold, italic and
//! reverse remain.

use ratatui::style::{Color, Modifier, Style};

/// Styles the TUI uses.
#[derive(Debug, Clone, Copy)]
#[allow(missing_docs)] // names say what they style
pub struct Theme {
    pub text: Style,
    pub dim: Style,
    pub heading: Style,
    pub code: Style,
    pub inline_code: Style,
    pub link: Style,
    pub user: Style,
    pub tool: Style,
    pub error: Style,
    pub warning: Style,
    pub notice: Style,
    pub added: Style,
    pub removed: Style,
    pub hunk: Style,
    pub accent: Style,
    pub reasoning: Style,
    pub selected: Style,
}

impl Theme {
    /// The theme, with or without colours.
    pub fn new(color: bool) -> Self {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let italic = Style::default().add_modifier(Modifier::ITALIC);
        if !color {
            return Self {
                text: Style::default(),
                dim: Style::default(),
                heading: bold,
                code: Style::default(),
                inline_code: Style::default(),
                link: Style::default().add_modifier(Modifier::UNDERLINED),
                user: bold,
                tool: bold,
                error: bold,
                warning: bold,
                notice: Style::default(),
                added: Style::default(),
                removed: Style::default(),
                hunk: Style::default(),
                accent: bold,
                reasoning: italic,
                selected: Style::default().add_modifier(Modifier::REVERSED),
            };
        }
        let fg = |c| Style::default().fg(c);
        Self {
            text: Style::default(),
            dim: fg(Color::DarkGray),
            heading: fg(Color::Cyan).add_modifier(Modifier::BOLD),
            code: fg(Color::LightYellow),
            inline_code: fg(Color::Yellow),
            link: fg(Color::Blue).add_modifier(Modifier::UNDERLINED),
            user: fg(Color::Cyan).add_modifier(Modifier::BOLD),
            tool: fg(Color::Magenta).add_modifier(Modifier::BOLD),
            error: fg(Color::Red).add_modifier(Modifier::BOLD),
            warning: fg(Color::Yellow),
            notice: fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
            added: fg(Color::Green),
            removed: fg(Color::Red),
            hunk: fg(Color::Cyan),
            accent: fg(Color::Cyan).add_modifier(Modifier::BOLD),
            reasoning: fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
            selected: Style::default().add_modifier(Modifier::REVERSED),
        }
    }
}
