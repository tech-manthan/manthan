//! The [`App`] parts of the terminal features that have their own switches: questions from
//! the agent, the rewind and resume pickers, Esc Esc, vim keys, and images and files put into
//! the input. Pure, like the rest of [`App`]: keys become [`Action`]s.

use std::path::Path;
use std::time::{Duration, Instant};

use crossterm::event::KeyEvent;
use manthan_agent_protocol::{ImageSource, UserContent};

use super::app::{Action, App};
use super::images::{self, Dropped};
use super::picker::{Choice, Picker};
use super::question::Outcome;
use super::vim;

/// How soon a second Esc must follow the first to open the rewind picker.
pub const DOUBLE_ESC: Duration = Duration::from_millis(800);

impl App {
    /// A key while a question is open.
    pub(crate) fn question_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let delay = Duration::from_millis(self.settings.approval_key_delay_ms);
        let Some(q) = self.questions.front_mut() else {
            return Vec::new();
        };
        match q.key(key, delay) {
            Outcome::Open => Vec::new(),
            Outcome::Done(request_id, response) => {
                self.questions.pop_front();
                let mut actions = vec![Action::Answer {
                    request_id,
                    response: response.clone(),
                }];
                // Ctrl+C on a question also stops the turn, as it does everywhere else.
                if response == manthan_agent_protocol::InputResponse::Cancel {
                    actions.push(Action::Interrupt);
                }
                actions
            }
        }
    }

    /// A key while a picker is open.
    pub(crate) fn picker_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let Some(picker) = &mut self.picker else {
            return Vec::new();
        };
        match picker.key(key) {
            Choice::Open => Vec::new(),
            Choice::Closed => {
                self.picker = None;
                Vec::new()
            }
            Choice::Rewind(checkpoint_id, scope) => {
                self.picker = None;
                vec![Action::Rewind {
                    checkpoint_id,
                    scope,
                    before: false,
                }]
            }
            Choice::RewindBefore(checkpoint_id, scope) => {
                self.picker = None;
                vec![Action::Rewind {
                    checkpoint_id,
                    scope,
                    before: true,
                }]
            }
            Choice::Resume(id) => {
                self.picker = None;
                vec![Action::ResumeSession(id)]
            }
        }
    }

    /// Opens `picker`, or says there is nothing to choose from.
    pub fn open_picker(&mut self, picker: Picker, empty: &str) {
        if picker.rows.is_empty() {
            self.notice(empty);
            return;
        }
        self.menu = None;
        self.status_notice = None;
        self.picker = Some(picker);
        self.scroll = 0;
    }

    /// Esc on an empty input: the second within [`DOUBLE_ESC`] opens the rewind picker
    /// (`ui.double_esc_rewind`); the first says so.
    pub(crate) fn double_esc(&mut self) -> Vec<Action> {
        if !self.settings.double_esc_rewind {
            return Vec::new();
        }
        let now = Instant::now();
        if self
            .last_esc
            .take()
            .is_some_and(|t| now.duration_since(t) <= DOUBLE_ESC)
        {
            return vec![Action::OpenRewind];
        }
        self.last_esc = Some(now);
        self.status_notice = Some("press Esc again to rewind to an earlier message".into());
        Vec::new()
    }

    /// Runs `key` through vim mode when it is on: `None` when vim took it, else the key for
    /// the normal handling.
    pub(crate) fn vim_key(&mut self, key: KeyEvent) -> Option<KeyEvent> {
        if !self.settings.vim_mode {
            return Some(key);
        }
        let vim = self.vim.get_or_insert_with(vim::Vim::default);
        // While a turn runs, Esc in insert mode still interrupts (as without vim mode) when
        // the input is empty: there is nothing to edit.
        if self.running && key.code == crossterm::event::KeyCode::Esc && self.input.is_empty() {
            return Some(key);
        }
        match vim.key(key, &mut self.input, &mut self.cursor) {
            vim::Outcome::Done => None,
            // Esc in normal mode keeps the text (without vim keys Esc clears the input).
            vim::Outcome::Pass(key)
                if key.code == crossterm::event::KeyCode::Esc
                    && !self.running
                    && !self.input.is_empty() =>
            {
                None
            }
            vim::Outcome::Pass(key) => Some(key),
        }
    }

    /// A paste that names files (a drag-in): images become chips, other files `@` mentions.
    /// `false` when the paste is ordinary text.
    pub(crate) fn drop_files(&mut self, text: &str) -> bool {
        let Some(cwd) = self.cwd.clone() else {
            return false;
        };
        let Some(files) = images::dropped_files(text, &cwd) else {
            return false;
        };
        let mut words = Vec::new();
        for f in files {
            match f {
                Dropped::Image(path) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                    let label = images::chip(self.images.len() + 1, name.as_deref());
                    self.images.push((
                        label.clone(),
                        UserContent::Image {
                            source: ImageSource::Path { path },
                        },
                    ));
                    words.push(label);
                }
                Dropped::File(path) => {
                    let shown = relative(&path, &cwd);
                    if shown.contains(char::is_whitespace) {
                        // An `@` mention is one word: a path with spaces goes as a chip.
                        let label = format!("[file: {shown}]");
                        self.images
                            .push((label.clone(), UserContent::Mention { path }));
                        words.push(label);
                    } else {
                        words.push(format!("@{shown}"));
                    }
                }
            }
        }
        let mut text = words.join(" ");
        text.push(' ');
        for c in text.chars() {
            self.insert_char(c);
        }
        true
    }

    /// A PNG from the clipboard arrived (Ctrl+V): a chip in the input.
    pub fn add_clipboard_image(&mut self, png: &[u8]) {
        let label = images::chip(self.images.len() + 1, None);
        self.images.push((
            label.clone(),
            UserContent::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: images::base64(png),
                },
            },
        ));
        for c in format!("{label} ").chars() {
            self.insert_char(c);
        }
        self.status_notice = Some(format!(
            "image pasted ({} KB); it goes with your next message",
            png.len().div_ceil(1024)
        ));
    }

    /// The images and files whose chips are still in `text` (a chip deleted from the input
    /// is dropped).
    pub(crate) fn take_images(&mut self, text: &str) -> Vec<UserContent> {
        std::mem::take(&mut self.images)
            .into_iter()
            .filter(|(label, _)| text.contains(label.as_str()))
            .map(|(_, source)| source)
            .collect()
    }
}

/// `path` relative to `cwd` when it is below it.
fn relative(path: &Path, cwd: &Path) -> String {
    // `/` between the names on every platform, as in the `@` suggestions.
    path.strip_prefix(cwd).map_or_else(
        |_| path.display().to_string(),
        |p| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        },
    )
}
