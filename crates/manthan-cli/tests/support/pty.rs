//! Runs the real `manthan` binary in a pseudo-terminal and reads its screen: the end-to-end
//! harness. Keys go in as the bytes a terminal sends; the output is fed through [`Screen`].
//! Every wait has a deadline and fails with the screen as it was, so a hang shows what the
//! program was doing.

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::screen::Screen;

/// How long a wait lasts before the test fails.
pub const WAIT: Duration = Duration::from_secs(20);

/// Keys as a terminal sends them.
pub mod keys {
    pub const ENTER: &str = "\r";
    pub const ESC: &str = "\x1b";
    pub const TAB: &str = "\t";
    pub const BACKTAB: &str = "\x1b[Z";
    pub const UP: &str = "\x1b[A";
    pub const DOWN: &str = "\x1b[B";
    pub const LEFT: &str = "\x1b[D";
    pub const PAGE_UP: &str = "\x1b[5~";
    pub const PAGE_DOWN: &str = "\x1b[6~";
    pub const CTRL_C: &str = "\x03";
    pub const CTRL_D: &str = "\x04";
    pub const CTRL_O: &str = "\x0f";
    pub const CTRL_U: &str = "\x15";

    /// `text` as a bracketed paste.
    pub fn paste(text: &str) -> String {
        format!("\x1b[200~{text}\x1b[201~")
    }
}

/// A program running in a pseudo-terminal.
pub struct Term {
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    writer: Arc<Mutex<Box<dyn std::io::Write + Send>>>,
    screen: Arc<Mutex<Screen>>,
    /// Every byte the program wrote.
    raw: Arc<Mutex<Vec<u8>>>,
}

impl Term {
    /// Starts `program args` in `cwd` with exactly `env` (plus `TERM`, `PATH` and the
    /// [`super::system_env`] variables), on a `cols` × `rows` terminal.
    pub fn spawn(
        program: &Path,
        args: &[&str],
        cwd: &Path,
        env: &[(&str, String)],
        cols: u16,
        rows: u16,
    ) -> Self {
        let pty = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty");
        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        cmd.cwd(cwd);
        cmd.env_clear();
        for (k, v) in super::system_env() {
            cmd.env(k, v);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("PATH", std::env::var("PATH").unwrap_or_default());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = pty.slave.spawn_command(cmd).expect("spawn");
        drop(pty.slave);
        let mut reader = pty.master.try_clone_reader().expect("reader");
        let writer: Arc<Mutex<Box<dyn std::io::Write + Send>>> =
            Arc::new(Mutex::new(pty.master.take_writer().expect("writer")));
        let screen = Arc::new(Mutex::new(Screen::new(cols.into(), rows.into())));
        let raw = Arc::new(Mutex::new(Vec::new()));
        {
            let screen = Arc::clone(&screen);
            let writer = Arc::clone(&writer);
            let raw = Arc::clone(&raw);
            std::thread::spawn(move || {
                let mut parser = vte::Parser::new();
                let mut buf = [0u8; 16 * 1024];
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    raw.lock().unwrap().extend_from_slice(&buf[..n]);
                    let answers: Vec<String> = {
                        let mut s = screen.lock().unwrap();
                        parser.advance(&mut *s, &buf[..n]);
                        let queries = std::mem::take(&mut s.queries);
                        queries
                            .into_iter()
                            .filter_map(|q| match q {
                                "cursor" => Some(format!("\x1b[{};{}R", 1, 1)),
                                "device" => Some("\x1b[?1;2c".to_owned()),
                                _ => None,
                            })
                            .collect()
                    };
                    for a in answers {
                        let mut w = writer.lock().unwrap();
                        let _ = w.write_all(a.as_bytes());
                        let _ = w.flush();
                    }
                }
            });
        }
        Self {
            master: pty.master,
            child,
            writer,
            screen,
            raw,
        }
    }

    /// Sends bytes as typed.
    pub fn send(&self, text: &str) {
        let mut w = self.writer.lock().unwrap();
        w.write_all(text.as_bytes()).unwrap();
        w.flush().unwrap();
    }

    /// Types `text` one key at a time (as a person types; a paste is [`keys::paste`]).
    pub fn type_text(&self, text: &str) {
        for c in text.chars() {
            self.send(&c.to_string());
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// The screen now.
    pub fn screen(&self) -> Screen {
        self.screen.lock().unwrap().clone()
    }

    /// The screen's text now.
    pub fn text(&self) -> String {
        self.screen().text()
    }

    /// Every byte the program wrote so far.
    pub fn raw(&self) -> Vec<u8> {
        self.raw.lock().unwrap().clone()
    }

    /// Waits until `done` holds for the screen; panics with the screen after [`WAIT`].
    pub fn wait_until(&self, what: &str, done: impl Fn(&Screen) -> bool) -> Screen {
        let deadline = Instant::now() + WAIT;
        loop {
            let screen = self.screen();
            if done(&screen) {
                return screen;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the screen:\n{}",
                screen.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits until the screen shows `needle`.
    pub fn wait_for(&self, needle: &str) -> Screen {
        self.wait_until(&format!("{needle:?}"), |s| s.text().contains(needle))
    }

    /// Waits until the screen no longer shows `needle`.
    pub fn wait_gone(&self, needle: &str) -> Screen {
        self.wait_until(&format!("{needle:?} to go"), |s| !s.text().contains(needle))
    }

    /// Waits until the TUI is idle: ready for input, no turn running.
    pub fn wait_idle(&self) -> Screen {
        self.wait_until("the input to be ready", |s| {
            let t = s.text();
            t.contains("Ask Manthan to do something") && !t.contains("working…")
        })
    }

    /// Changes the terminal's size (the program gets SIGWINCH).
    pub fn resize(&self, cols: u16, rows: u16) {
        self.screen.lock().unwrap().resize(cols.into(), rows.into());
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
    }

    /// Waits for the program to exit; its exit code.
    pub fn wait_exit(&mut self) -> u32 {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                // Let the reader take the last output.
                std::thread::sleep(Duration::from_millis(50));
                return status.exit_code();
            }
            assert!(
                Instant::now() < deadline,
                "the program did not exit; the screen:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
