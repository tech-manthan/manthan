//! Colours: three palettes (`ui.theme`: dark, light, high contrast). With colour off
//! (`ui.color = false` or `NO_COLOR`) only bold, italic, underline and reverse remain.

use manthan_agent_core::config::UiTheme;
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
    /// Syntax colours in diffs.
    pub keyword: Style,
    pub string: Style,
    pub comment: Style,
    pub number: Style,
    pub type_name: Style,
    /// A pasted-text or image chip in the input.
    pub chip: Style,
}

impl Theme {
    /// The dark theme, with or without colours.
    pub fn new(color: bool) -> Self {
        Self::named(UiTheme::Dark, color)
    }

    /// The theme `name`, with or without colours.
    pub fn named(name: UiTheme, color: bool) -> Self {
        if !color {
            return Self::plain();
        }
        match name {
            UiTheme::Light => Self::light(),
            UiTheme::HighContrast => Self::high_contrast(),
            UiTheme::Dark => Self::dark(),
        }
    }

    fn plain() -> Self {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let italic = Style::default().add_modifier(Modifier::ITALIC);
        Self {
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
            keyword: Style::default(),
            string: Style::default(),
            comment: Style::default(),
            number: Style::default(),
            type_name: Style::default(),
            chip: Style::default().add_modifier(Modifier::REVERSED),
        }
    }

    fn dark() -> Self {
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
            keyword: fg(Color::LightMagenta),
            string: fg(Color::LightGreen),
            comment: fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
            number: fg(Color::LightCyan),
            type_name: fg(Color::LightYellow),
            chip: Style::default().fg(Color::Black).bg(Color::Cyan),
        }
    }

    /// For light backgrounds: no light grey or yellow text, which is hard to read on white.
    fn light() -> Self {
        let fg = |c| Style::default().fg(c);
        Self {
            text: Style::default(),
            dim: fg(Color::Gray),
            heading: fg(Color::Blue).add_modifier(Modifier::BOLD),
            code: fg(Color::Rgb(0x6a, 0x3d, 0x00)),
            inline_code: fg(Color::Rgb(0x8a, 0x4b, 0x00)),
            link: fg(Color::Blue).add_modifier(Modifier::UNDERLINED),
            user: fg(Color::Blue).add_modifier(Modifier::BOLD),
            tool: fg(Color::Magenta).add_modifier(Modifier::BOLD),
            error: fg(Color::Red).add_modifier(Modifier::BOLD),
            warning: fg(Color::Rgb(0x9a, 0x5b, 0x00)),
            notice: fg(Color::Gray).add_modifier(Modifier::ITALIC),
            added: fg(Color::Rgb(0x1a, 0x7f, 0x37)),
            removed: fg(Color::Rgb(0xcf, 0x22, 0x2e)),
            hunk: fg(Color::Blue),
            accent: fg(Color::Blue).add_modifier(Modifier::BOLD),
            reasoning: fg(Color::Gray).add_modifier(Modifier::ITALIC),
            selected: Style::default().add_modifier(Modifier::REVERSED),
            keyword: fg(Color::Rgb(0x82, 0x1f, 0xa8)),
            string: fg(Color::Rgb(0x0a, 0x6e, 0x31)),
            comment: fg(Color::Gray).add_modifier(Modifier::ITALIC),
            number: fg(Color::Rgb(0x05, 0x50, 0xae)),
            type_name: fg(Color::Rgb(0x95, 0x38, 0x00)),
            chip: Style::default().fg(Color::White).bg(Color::Blue),
        }
    }

    /// Strong colours only, nothing dimmed: every line is as easy to read as the text.
    fn high_contrast() -> Self {
        let fg = |c| Style::default().fg(c);
        let bold = |c| fg(c).add_modifier(Modifier::BOLD);
        Self {
            text: Style::default(),
            dim: Style::default(),
            heading: bold(Color::LightCyan).add_modifier(Modifier::UNDERLINED),
            code: fg(Color::LightYellow),
            inline_code: bold(Color::LightYellow),
            link: bold(Color::LightBlue).add_modifier(Modifier::UNDERLINED),
            user: bold(Color::White),
            tool: bold(Color::LightMagenta),
            error: bold(Color::LightRed),
            warning: bold(Color::LightYellow),
            notice: Style::default().add_modifier(Modifier::ITALIC),
            added: bold(Color::LightGreen),
            removed: bold(Color::LightRed),
            hunk: bold(Color::LightCyan),
            accent: bold(Color::LightCyan),
            reasoning: Style::default().add_modifier(Modifier::ITALIC),
            selected: Style::default()
                .fg(Color::Black)
                .bg(Color::White)
                .add_modifier(Modifier::BOLD),
            keyword: bold(Color::LightMagenta),
            string: fg(Color::LightGreen),
            comment: fg(Color::White).add_modifier(Modifier::ITALIC),
            number: fg(Color::LightCyan),
            type_name: fg(Color::LightYellow),
            chip: Style::default()
                .fg(Color::Black)
                .bg(Color::LightYellow)
                .add_modifier(Modifier::BOLD),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_differ_and_plain_has_no_colour() {
        let dark = Theme::named(UiTheme::Dark, true);
        let light = Theme::named(UiTheme::Light, true);
        let high = Theme::named(UiTheme::HighContrast, true);
        assert_ne!(dark.dim, light.dim);
        assert_ne!(dark.keyword, high.keyword);
        // High contrast dims nothing.
        assert_eq!(high.dim, Style::default());
        assert!(high.notice.fg.is_none());
        // Light has no grey-on-white dark grey and no plain yellow text.
        assert_ne!(light.dim.fg, Some(Color::DarkGray));
        assert_ne!(light.warning.fg, Some(Color::Yellow));
        for name in [UiTheme::Dark, UiTheme::Light, UiTheme::HighContrast] {
            let plain = Theme::named(name, false);
            for s in [plain.dim, plain.keyword, plain.added, plain.chip] {
                assert!(s.fg.is_none() && s.bg.is_none());
            }
        }
    }
}
