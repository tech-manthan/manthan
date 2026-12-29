//! Vim keys for the input (`ui.vim_mode`). Insert mode types as usual; Esc goes to normal
//! mode, where the keys move and edit: `h l 0 ^ $ w b e j k`, `i a I A o O`, `x X D C`,
//! `dd cc yy`, `d`/`c`/`y` with a motion (`w b e $ 0`), `p P` and `u`. Enter sends from either
//! mode; in normal mode Esc interrupts a running turn, and `j`/`k` on a one-line input walk the
//! history. Keys with Ctrl or Alt always do what they do without vim mode.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The mode of the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Typing.
    #[default]
    Insert,
    /// Moving and editing.
    Normal,
}

/// The vim state of the input.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vim {
    /// Insert or normal.
    pub mode: Mode,
    /// An operator (`d`, `c`, `y`) waiting for its motion.
    pending: Option<char>,
    /// What `y`, `d` and `x` took last (`p` puts it back).
    register: String,
    /// Earlier states of the input, for `u`.
    undo: Vec<(String, usize)>,
}

/// What became of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Vim took it.
    Done,
    /// The interface handles this key as without vim mode.
    Pass(KeyEvent),
}

/// Most undo steps kept.
const UNDO: usize = 100;

impl Vim {
    /// The mode's name for the input box ("NORMAL", or `None` in insert mode).
    pub fn label(&self) -> Option<&'static str> {
        match (self.mode, self.pending) {
            (Mode::Normal, Some(_)) => Some("NORMAL (operator)"),
            (Mode::Normal, None) => Some("NORMAL"),
            (Mode::Insert, _) => None,
        }
    }

    /// Back to insert mode (after a message was sent).
    pub fn reset(&mut self) {
        self.mode = Mode::Insert;
        self.pending = None;
    }

    /// Handles `key` on `input` with the cursor at character `cursor`.
    pub fn key(&mut self, key: KeyEvent, input: &mut String, cursor: &mut usize) -> Outcome {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Outcome::Pass(key);
        }
        match self.mode {
            Mode::Insert => {
                if key.code == KeyCode::Esc {
                    self.mode = Mode::Normal;
                    *cursor = cursor.saturating_sub(1).min(last_index(input));
                    return Outcome::Done;
                }
                if matches!(
                    key.code,
                    KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Delete
                ) {
                    self.snapshot(input, *cursor);
                }
                Outcome::Pass(key)
            }
            Mode::Normal => self.normal(key, input, cursor),
        }
    }

    fn snapshot(&mut self, input: &str, cursor: usize) {
        if self.undo.last().is_none_or(|(t, _)| t != input) {
            self.undo.push((input.to_owned(), cursor));
            if self.undo.len() > UNDO {
                self.undo.remove(0);
            }
        }
    }

    #[allow(clippy::too_many_lines)] // one arm per normal-mode key
    fn normal(&mut self, key: KeyEvent, input: &mut String, cursor: &mut usize) -> Outcome {
        let chars: Vec<char> = input.chars().collect();
        let KeyCode::Char(c) = key.code else {
            self.pending = None;
            return match key.code {
                KeyCode::Left => {
                    *cursor = cursor.saturating_sub(1);
                    Outcome::Done
                }
                KeyCode::Right => {
                    *cursor = (*cursor + 1).min(last_index(input));
                    Outcome::Done
                }
                // Esc stays in normal mode; while a turn runs it interrupts (passed on), and on
                // an empty input it counts towards Esc Esc.
                _ => Outcome::Pass(key),
            };
        };
        if let Some(op) = self.pending.take() {
            return self.operator(op, c, input, cursor);
        }
        let line = line_bounds(&chars, *cursor);
        match c {
            'h' => *cursor = cursor.saturating_sub(1).max(line.0),
            'l' => *cursor = (*cursor + 1).min(line.1.saturating_sub(1).max(line.0)),
            '0' => *cursor = line.0,
            '^' => {
                *cursor = (line.0..line.1)
                    .find(|&i| !chars[i].is_whitespace())
                    .unwrap_or(line.0);
            }
            '$' => *cursor = line.1.saturating_sub(1).max(line.0),
            'w' => *cursor = next_word(&chars, *cursor).min(last_index(input)),
            'b' => *cursor = previous_word(&chars, *cursor),
            'e' => *cursor = word_end(&chars, *cursor),
            'j' | 'k' => {
                let down = c == 'j';
                match vertical(&chars, *cursor, down) {
                    Some(to) => *cursor = to,
                    // One line: the history, as Up and Down do.
                    None if !chars.contains(&'\n') => {
                        return Outcome::Pass(KeyEvent::new(
                            if down { KeyCode::Down } else { KeyCode::Up },
                            KeyModifiers::NONE,
                        ));
                    }
                    None => {}
                }
            }
            'i' => self.mode = Mode::Insert,
            'a' => {
                self.mode = Mode::Insert;
                *cursor = (*cursor + 1).min(line.1);
            }
            'I' => {
                self.mode = Mode::Insert;
                *cursor = line.0;
            }
            'A' => {
                self.mode = Mode::Insert;
                *cursor = line.1;
            }
            'o' | 'O' => {
                self.snapshot(input, *cursor);
                let at = if c == 'o' { line.1 } else { line.0 };
                let mut v = chars.clone();
                v.insert(at, '\n');
                *input = v.into_iter().collect();
                *cursor = if c == 'o' { at + 1 } else { at };
                self.mode = Mode::Insert;
            }
            'x' | 'X' => {
                let at = if c == 'x' {
                    Some(*cursor).filter(|&i| i < line.1)
                } else {
                    cursor.checked_sub(1).filter(|&i| i >= line.0)
                };
                if let Some(at) = at {
                    self.snapshot(input, *cursor);
                    self.cut(input, at, at + 1);
                    *cursor = at.min(last_index(input));
                }
            }
            'D' | 'C' => {
                self.snapshot(input, *cursor);
                self.cut(input, *cursor, line.1);
                if c == 'C' {
                    self.mode = Mode::Insert;
                } else {
                    *cursor = cursor.saturating_sub(1).max(line.0).min(last_index(input));
                }
            }
            'd' | 'c' | 'y' => self.pending = Some(c),
            'p' | 'P' => {
                if !self.register.is_empty() {
                    self.snapshot(input, *cursor);
                    let at = if c == 'p' && !chars.is_empty() {
                        (*cursor + 1).min(chars.len())
                    } else {
                        *cursor
                    };
                    let mut v = chars;
                    let put: Vec<char> = self.register.chars().collect();
                    let n = put.len();
                    v.splice(at..at, put);
                    *input = v.into_iter().collect();
                    *cursor = at + n - 1;
                }
            }
            'u' => {
                if let Some((text, at)) = self.undo.pop() {
                    *input = text;
                    *cursor = at.min(input.chars().count());
                }
            }
            _ => {}
        }
        Outcome::Done
    }

    /// `op` (`d`, `c`, `y`) with the motion `motion`.
    fn operator(
        &mut self,
        op: char,
        motion: char,
        input: &mut String,
        cursor: &mut usize,
    ) -> Outcome {
        let chars: Vec<char> = input.chars().collect();
        let line = line_bounds(&chars, *cursor);
        let range = match motion {
            m if m == op => {
                // `dd`, `cc`, `yy`: the whole line (with its line end for `dd`).
                let end = if op == 'd' && line.1 < chars.len() {
                    line.1 + 1
                } else {
                    line.1
                };
                let start = if op == 'd' && line.1 == chars.len() && line.0 > 0 {
                    line.0 - 1
                } else {
                    line.0
                };
                (start, end)
            }
            // `cw` on a word changes to its end, as `ce` (vim's own rule).
            'w' if op == 'c' && chars.get(*cursor).is_some_and(|c| !c.is_whitespace()) => (
                *cursor,
                (word_end_here(&chars, *cursor) + 1).min(chars.len()),
            ),
            'w' => (*cursor, next_word(&chars, *cursor).min(line.1.max(*cursor))),
            'e' => (*cursor, (word_end(&chars, *cursor) + 1).min(chars.len())),
            'b' => (previous_word(&chars, *cursor), *cursor),
            '$' => (*cursor, line.1),
            '0' => (line.0, *cursor),
            _ => return Outcome::Done,
        };
        let (start, end) = (range.0.min(range.1), range.0.max(range.1));
        if op == 'y' {
            self.register = chars[start..end].iter().collect();
            *cursor = start;
            return Outcome::Done;
        }
        self.snapshot(input, *cursor);
        self.cut(input, start, end);
        *cursor = start.min(input.chars().count());
        if op == 'c' {
            self.mode = Mode::Insert;
        } else {
            *cursor = (*cursor).min(last_index(input));
        }
        Outcome::Done
    }

    /// Removes characters `start..end` into the register.
    fn cut(&mut self, input: &mut String, start: usize, end: usize) {
        let mut chars: Vec<char> = input.chars().collect();
        let end = end.min(chars.len());
        if start >= end {
            return;
        }
        self.register = chars.drain(start..end).collect();
        *input = chars.into_iter().collect();
    }
}

/// The last character's index (0 for an empty input).
fn last_index(input: &str) -> usize {
    input.chars().count().saturating_sub(1)
}

/// The start of the line holding `at` and its end (the index of its `\n`, or the length).
fn line_bounds(chars: &[char], at: usize) -> (usize, usize) {
    let at = at.min(chars.len());
    let start = chars[..at]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |i| i + 1);
    let end = chars[at..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(chars.len(), |i| at + i);
    (start, end)
}

fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

/// The start of the next word after `at`.
fn next_word(chars: &[char], at: usize) -> usize {
    let mut i = at;
    if i >= chars.len() {
        return chars.len();
    }
    let start = class(chars[i]);
    while i < chars.len() && class(chars[i]) == start && start != 0 {
        i += 1;
    }
    while i < chars.len() && class(chars[i]) == 0 {
        i += 1;
    }
    i
}

/// The start of the word before `at`.
fn previous_word(chars: &[char], at: usize) -> usize {
    let mut i = at.min(chars.len());
    while i > 0 && class(chars[i - 1]) == 0 {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    let c = class(chars[i - 1]);
    while i > 0 && class(chars[i - 1]) == c {
        i -= 1;
    }
    i
}

/// The end of the word at or after `at`.
fn word_end(chars: &[char], at: usize) -> usize {
    let mut i = (at + 1).min(chars.len());
    while i < chars.len() && class(chars[i]) == 0 {
        i += 1;
    }
    if i >= chars.len() {
        return chars.len().saturating_sub(1);
    }
    let c = class(chars[i]);
    while i + 1 < chars.len() && class(chars[i + 1]) == c {
        i += 1;
    }
    i
}

/// The end of the word under `at` (`at` itself when the word is one character).
fn word_end_here(chars: &[char], at: usize) -> usize {
    let c = class(chars[at]);
    let mut i = at;
    while i + 1 < chars.len() && class(chars[i + 1]) == c {
        i += 1;
    }
    i
}

/// The same column on the line below (or above); `None` at the last (or first) line.
fn vertical(chars: &[char], at: usize, down: bool) -> Option<usize> {
    let (start, end) = line_bounds(chars, at);
    let column = at - start;
    if down {
        if end >= chars.len() {
            return None;
        }
        let (s, e) = line_bounds(chars, end + 1);
        Some((s + column).min(e))
    } else {
        if start == 0 {
            return None;
        }
        let (s, e) = line_bounds(chars, start - 1);
        Some((s + column).min(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ed {
        vim: Vim,
        input: String,
        cursor: usize,
    }

    impl Ed {
        fn new(text: &str) -> Self {
            Self {
                vim: Vim::default(),
                input: text.to_owned(),
                cursor: text.chars().count(),
            }
        }

        fn keys(&mut self, keys: &str) -> Vec<Outcome> {
            keys.chars()
                .map(|c| {
                    let code = match c {
                        '⎋' => KeyCode::Esc,
                        '←' => KeyCode::Left,
                        '→' => KeyCode::Right,
                        c => KeyCode::Char(c),
                    };
                    let out = self.vim.key(
                        KeyEvent::new(code, KeyModifiers::NONE),
                        &mut self.input,
                        &mut self.cursor,
                    );
                    // Insert mode: the interface types the character.
                    if let Outcome::Pass(KeyEvent {
                        code: KeyCode::Char(ch),
                        ..
                    }) = out
                    {
                        let at = self
                            .input
                            .char_indices()
                            .nth(self.cursor)
                            .map_or(self.input.len(), |(i, _)| i);
                        self.input.insert(at, ch);
                        self.cursor += 1;
                    }
                    out
                })
                .collect()
        }
    }

    #[test]
    fn esc_enters_normal_mode_and_i_a_go_back() {
        let mut e = Ed::new("hello");
        e.keys("⎋");
        assert_eq!(e.vim.mode, Mode::Normal);
        assert_eq!(e.vim.label(), Some("NORMAL"));
        assert_eq!(e.cursor, 4);
        e.keys("0iX");
        assert_eq!(e.input, "Xhello");
        e.keys("⎋A!");
        assert_eq!(e.input, "Xhello!");
        e.keys("⎋I>");
        assert_eq!(e.input, ">Xhello!");
        e.keys("⎋$a.");
        assert_eq!(e.input, ">Xhello!.");
    }

    #[test]
    fn motions_and_deletes() {
        let mut e = Ed::new("one two three");
        e.keys("⎋0w");
        assert_eq!(e.cursor, 4);
        e.keys("e");
        assert_eq!(e.cursor, 6);
        e.keys("b");
        assert_eq!(e.cursor, 4);
        e.keys("dw");
        assert_eq!(e.input, "one three");
        e.keys("x");
        assert_eq!(e.input, "one hree");
        e.keys("u");
        assert_eq!(e.input, "one three");
        e.keys("u");
        assert_eq!(e.input, "one two three");
        e.keys("0D");
        assert_eq!(e.input, "");
        assert_eq!(e.cursor, 0);
        // Keys on an empty input do not panic.
        e.keys("xXwbe$0hljkdwddppu");
    }

    #[test]
    fn change_yank_and_put() {
        let mut e = Ed::new("alpha beta");
        e.keys("⎋0cwgamma⎋");
        assert_eq!(e.input, "gamma beta");
        let mut e = Ed::new("alpha beta");
        e.keys("⎋0yw$p");
        assert_eq!(e.input, "alpha betaalpha ");
        let mut e = Ed::new("alpha beta");
        e.keys("⎋0wC!");
        assert_eq!(e.input, "alpha !");
        let mut e = Ed::new("abc");
        e.keys("⎋0lX");
        assert_eq!(e.input, "bc");
        e.keys("d$");
        assert_eq!(e.input, "");
    }

    #[test]
    fn lines() {
        let mut e = Ed::new("first\nsecond\nthird");
        e.keys("⎋");
        e.keys("k");
        assert_eq!(e.cursor, 10, "same column on the line above");
        e.keys("dd");
        assert_eq!(e.input, "first\nthird");
        e.keys("ddu");
        assert_eq!(e.input, "first\nthird");
        e.keys("ggjdd");
        assert_eq!(e.input, "first");
        e.keys("oline");
        assert_eq!(e.input, "first\nline");
        e.keys("⎋kOtop");
        assert_eq!(e.input, "top\nfirst\nline");
        // `j` and `k` on one line are Down and Up (the history).
        let mut e = Ed::new("one line");
        let out = e.keys("⎋k");
        assert_eq!(
            out[1],
            Outcome::Pass(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))
        );
    }

    #[test]
    fn modified_keys_and_esc_in_normal_mode_pass() {
        let mut e = Ed::new("x");
        let ctrl = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            e.vim.key(ctrl, &mut e.input, &mut e.cursor),
            Outcome::Pass(ctrl)
        );
        e.keys("⎋");
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(
            e.vim.key(esc, &mut e.input, &mut e.cursor),
            Outcome::Pass(esc)
        );
        e.keys("d");
        assert_eq!(e.vim.label(), Some("NORMAL (operator)"));
        e.vim.reset();
        assert_eq!(e.vim.mode, Mode::Insert);
        // Arrows move in normal mode.
        let mut e = Ed::new("abc");
        e.keys("⎋←←→");
        assert_eq!(e.cursor, 1);
    }
}
