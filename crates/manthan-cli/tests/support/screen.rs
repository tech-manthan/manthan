//! A small terminal screen model: what a VT100/xterm terminal would show after the bytes the
//! TUI wrote (enough of it for ratatui and crossterm: cursor moves, erase, scroll regions, the
//! alternate screen, SGR), so tests can read the screen as text.

use ratatui::text::Span;
use vte::{Params, Perform};

/// The screen and what the program asked of the terminal.
#[derive(Debug, Clone)]
pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    grid: Vec<Vec<char>>,
    x: usize,
    y: usize,
    top: usize,
    bottom: usize,
    saved: (usize, usize),
    /// The alternate screen is on.
    pub alternate: bool,
    /// Every SGR parameter seen (38/48 and 30–37/90–97: colours were used).
    pub sgr: std::collections::BTreeSet<u16>,
    /// OSC strings (52: clipboard).
    pub osc: Vec<String>,
    /// Queries the program sent that a terminal answers: `"cursor"` (CSI 6n), `"device"` (CSI c),
    /// `"keyboard"` (CSI ? u).
    pub queries: Vec<&'static str>,
    /// Bracketed paste is on.
    pub bracketed_paste: bool,
}

/// A wide character's second cell.
const CONT: char = '\0';

impl Screen {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            grid: vec![vec![' '; cols]; rows],
            x: 0,
            y: 0,
            top: 0,
            bottom: rows - 1,
            saved: (0, 0),
            alternate: false,
            sgr: std::collections::BTreeSet::new(),
            osc: Vec::new(),
            queries: Vec::new(),
            bracketed_paste: false,
        }
    }

    /// A new size: the content is dropped (the program redraws on resize).
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let alternate = self.alternate;
        let sgr = std::mem::take(&mut self.sgr);
        *self = Self::new(cols, rows);
        self.alternate = alternate;
        self.sgr = sgr;
    }

    /// The screen as text: one line per row, trailing spaces removed.
    pub fn text(&self) -> String {
        self.grid
            .iter()
            .map(|row| {
                let line: String = row.iter().filter(|c| **c != CONT).collect();
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Row `y` as text.
    pub fn row(&self, y: usize) -> String {
        let line: String = self.grid[y].iter().filter(|c| **c != CONT).collect();
        line.trim_end().to_owned()
    }

    /// Whether colours (not only bold or reverse) were used.
    pub fn used_colour(&self) -> bool {
        self.sgr
            .iter()
            .any(|p| matches!(p, 30..=37 | 38 | 40..=47 | 48 | 90..=97 | 100..=107))
    }

    fn clear_rows(&mut self, from: usize, to: usize) {
        for row in &mut self.grid[from..to] {
            row.fill(' ');
        }
    }

    fn scroll_up(&mut self, n: usize) {
        for _ in 0..n {
            self.grid.remove(self.top);
            self.grid.insert(self.bottom, vec![' '; self.cols]);
        }
    }

    fn scroll_down(&mut self, n: usize) {
        for _ in 0..n {
            self.grid.remove(self.bottom);
            self.grid.insert(self.top, vec![' '; self.cols]);
        }
    }

    fn line_feed(&mut self) {
        if self.y == self.bottom {
            self.scroll_up(1);
        } else if self.y + 1 < self.rows {
            self.y += 1;
        }
    }
}

fn width(c: char) -> usize {
    Span::raw(c.to_string()).width()
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        let w = width(c);
        if w == 0 {
            return;
        }
        if self.x + w > self.cols {
            self.x = 0;
            self.line_feed();
        }
        self.grid[self.y][self.x] = c;
        if w == 2 && self.x + 1 < self.cols {
            self.grid[self.y][self.x + 1] = CONT;
        }
        self.x += w;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.x = 0,
            b'\n' | 0x0b | 0x0c => self.line_feed(),
            0x08 => self.x = self.x.saturating_sub(1),
            b'\t' => self.x = ((self.x / 8 + 1) * 8).min(self.cols - 1),
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell: bool) {
        let text: Vec<String> = params
            .iter()
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect();
        self.osc.push(text.join(";"));
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, byte: u8) {
        match byte {
            b'7' => self.saved = (self.x, self.y),
            b'8' => (self.x, self.y) = self.saved,
            b'M' => {
                if self.y == self.top {
                    self.scroll_down(1);
                } else {
                    self.y = self.y.saturating_sub(1);
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_lines)] // one arm per sequence
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let nums: Vec<u16> = params
            .iter()
            .map(|p| p.first().copied().unwrap_or(0))
            .collect();
        let arg = |i: usize, default: usize| -> usize {
            nums.get(i)
                .copied()
                .filter(|n| *n != 0)
                .map_or(default, usize::from)
        };
        if intermediates.first() == Some(&b'?') {
            match action {
                'h' | 'l' => {
                    for n in &nums {
                        match n {
                            1049 | 1047 | 47 => {
                                self.alternate = action == 'h';
                                self.clear_rows(0, self.rows);
                            }
                            2004 => self.bracketed_paste = action == 'h',
                            _ => {}
                        }
                    }
                }
                'u' => self.queries.push("keyboard"),
                _ => {}
            }
            return;
        }
        if !intermediates.is_empty() {
            return;
        }
        match action {
            'H' | 'f' => {
                self.y = (arg(0, 1) - 1).min(self.rows - 1);
                self.x = (arg(1, 1) - 1).min(self.cols - 1);
            }
            'A' => self.y = self.y.saturating_sub(arg(0, 1)),
            'B' => self.y = (self.y + arg(0, 1)).min(self.rows - 1),
            'C' => self.x = (self.x + arg(0, 1)).min(self.cols - 1),
            'D' => self.x = self.x.saturating_sub(arg(0, 1)),
            'G' => self.x = (arg(0, 1) - 1).min(self.cols - 1),
            'd' => self.y = (arg(0, 1) - 1).min(self.rows - 1),
            'J' => match nums.first().copied().unwrap_or(0) {
                0 => {
                    let (x, y) = (self.x, self.y);
                    self.grid[y][x..].fill(' ');
                    self.clear_rows(y + 1, self.rows);
                }
                1 => {
                    let (x, y) = (self.x, self.y);
                    self.clear_rows(0, y);
                    self.grid[y][..=x.min(self.cols - 1)].fill(' ');
                }
                _ => self.clear_rows(0, self.rows),
            },
            'K' => {
                let (x, y) = (self.x, self.y);
                match nums.first().copied().unwrap_or(0) {
                    0 => self.grid[y][x..].fill(' '),
                    1 => self.grid[y][..=x.min(self.cols - 1)].fill(' '),
                    _ => self.grid[y].fill(' '),
                }
            }
            'm' => {
                if nums.is_empty() {
                    self.sgr.insert(0);
                }
                // Colour parameters carry their values (`38;5;n`): only the kinds matter.
                let mut skip = 0;
                for n in &nums {
                    if skip > 0 {
                        skip -= 1;
                        continue;
                    }
                    self.sgr.insert(*n);
                    if matches!(n, 38 | 48 | 58) {
                        skip = 2;
                    }
                }
            }
            'r' => {
                self.top = arg(0, 1) - 1;
                self.bottom = (arg(1, self.rows) - 1).min(self.rows - 1);
                self.x = 0;
                self.y = 0;
            }
            'S' => self.scroll_up(arg(0, 1)),
            'T' => self.scroll_down(arg(0, 1)),
            'L' => {
                for _ in 0..arg(0, 1) {
                    self.grid.remove(self.bottom);
                    self.grid.insert(self.y, vec![' '; self.cols]);
                }
            }
            'M' => {
                for _ in 0..arg(0, 1) {
                    self.grid.remove(self.y);
                    self.grid.insert(self.bottom, vec![' '; self.cols]);
                }
            }
            'X' => {
                let (x, y) = (self.x, self.y);
                let end = (x + arg(0, 1)).min(self.cols);
                self.grid[y][x..end].fill(' ');
            }
            'P' => {
                let (x, y) = (self.x, self.y);
                for _ in 0..arg(0, 1).min(self.cols - x) {
                    self.grid[y].remove(x);
                    self.grid[y].push(' ');
                }
            }
            '@' => {
                let (x, y) = (self.x, self.y);
                for _ in 0..arg(0, 1).min(self.cols - x) {
                    self.grid[y].insert(x, ' ');
                    self.grid[y].pop();
                }
            }
            'n' if nums.first() == Some(&6) => self.queries.push("cursor"),
            'c' => self.queries.push("device"),
            _ => {}
        }
    }
}
