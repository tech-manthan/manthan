//! A list to choose one entry from, drawn above the input: the checkpoints of the session
//! (Esc Esc, to rewind to an earlier message) and the project's sessions (`manthan --resume`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use manthan_agent_protocol::{CheckpointId, RewindScope, ThreadId, TurnId, UnixMillis};
use manthan_store::{CheckpointRecord, SessionMeta};

/// What the list is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerKind {
    /// Rewind: one checkpoint per row, and what to put back.
    Rewind {
        /// The checkpoints, in row order.
        ids: Vec<CheckpointId>,
        /// Files, the conversation or both (Tab changes it).
        scope: RewindScope,
    },
    /// Resume: one session per row.
    Resume {
        /// The sessions, in row order.
        ids: Vec<ThreadId>,
    },
}

/// One row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// What it is (the message, the session title).
    pub label: String,
    /// More about it (age, files).
    pub detail: String,
}

/// The open list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picker {
    /// What it is for.
    pub kind: PickerKind,
    /// The heading.
    pub title: String,
    /// Rows.
    pub rows: Vec<Row>,
    /// Highlighted row.
    pub selected: usize,
}

/// Most rows shown at once (the list scrolls with the highlight).
pub const VISIBLE: usize = 8;

/// What a key did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Still open.
    Open,
    /// Closed without a choice.
    Closed,
    /// Rewind to this checkpoint.
    Rewind(CheckpointId, RewindScope),
    /// Rewind to the state before this checkpoint's turn (the last row: before the first
    /// turn the session still has).
    RewindBefore(CheckpointId, RewindScope),
    /// Open this session.
    Resume(ThreadId),
}

impl Picker {
    /// The rewind list for `list` (oldest first, as the store gives it): newest first, each row
    /// labelled with the message that started its turn when it is known.
    pub fn rewind(
        list: &[CheckpointRecord],
        prompts: &dyn Fn(TurnId) -> Option<String>,
        now: UnixMillis,
    ) -> Self {
        let mut ids = Vec::new();
        let mut rows = Vec::new();
        for record in list.iter().rev() {
            let c = &record.checkpoint;
            ids.push(c.id);
            let label = prompts(c.turn_id).map_or_else(
                || "(a turn of this session)".to_owned(),
                |p| first_line(&p, 70),
            );
            let files = match c.files.len() {
                0 => "no file changes".to_owned(),
                1 => "1 file".to_owned(),
                n => format!("{n} files"),
            };
            rows.push(Row {
                label,
                detail: format!("{}, {files}", ago(now, c.created_at)),
            });
        }
        if !rows.is_empty() {
            rows.push(Row {
                label: "(before the first message: undo every turn)".to_owned(),
                detail: String::new(),
            });
        }
        Self {
            kind: PickerKind::Rewind {
                ids,
                scope: RewindScope::Both,
            },
            title: "Rewind to the state after".to_owned(),
            rows,
            selected: 0,
        }
    }

    /// The resume list for `sessions` (newest first).
    pub fn resume(sessions: &[SessionMeta], now: UnixMillis) -> Self {
        Self {
            kind: PickerKind::Resume {
                ids: sessions.iter().map(|m| m.id).collect(),
            },
            title: "Resume a session".to_owned(),
            rows: sessions
                .iter()
                .map(|m| Row {
                    label: m
                        .title
                        .as_deref()
                        .map_or_else(|| "(no title)".to_owned(), |t| first_line(t, 70)),
                    detail: format!("{}, {}", ago(now, m.updated_at), m.id),
                })
                .collect(),
            selected: 0,
        }
    }

    /// The first row shown, so the highlight stays in view.
    pub fn first_visible(&self) -> usize {
        self.selected.saturating_sub(VISIBLE - 1)
    }

    /// The keys line under the rows.
    pub fn keys(&self) -> String {
        match &self.kind {
            PickerKind::Rewind { scope, .. } => format!(
                "↑↓ choose · Enter rewind · Tab what to put back: {} · Esc close",
                scope_name(*scope)
            ),
            PickerKind::Resume { .. } => "↑↓ choose · Enter open · Esc close".to_owned(),
        }
    }

    /// Reacts to a key.
    pub fn key(&mut self, key: KeyEvent) -> Choice {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return Choice::Closed,
            KeyCode::Char('c') if ctrl => return Choice::Closed,
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.rows.len().saturating_sub(1));
            }
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(VISIBLE),
            KeyCode::PageDown => {
                self.selected = (self.selected + VISIBLE).min(self.rows.len().saturating_sub(1));
            }
            KeyCode::Tab | KeyCode::BackTab => {
                if let PickerKind::Rewind { scope, .. } = &mut self.kind {
                    *scope = match scope {
                        RewindScope::Both => RewindScope::Conversation,
                        RewindScope::Conversation => RewindScope::Files,
                        RewindScope::Files => RewindScope::Both,
                    };
                }
            }
            KeyCode::Enter => {
                return match &self.kind {
                    PickerKind::Rewind { ids, scope } => match ids.get(self.selected) {
                        Some(id) => Choice::Rewind(*id, *scope),
                        None if self.selected == ids.len() => ids
                            .last()
                            .map_or(Choice::Closed, |id| Choice::RewindBefore(*id, *scope)),
                        None => Choice::Closed,
                    },
                    PickerKind::Resume { ids } => ids
                        .get(self.selected)
                        .map_or(Choice::Closed, |id| Choice::Resume(*id)),
                };
            }
            _ => {}
        }
        Choice::Open
    }
}

/// How the scope reads in the keys line.
pub fn scope_name(scope: RewindScope) -> &'static str {
    match scope {
        RewindScope::Both => "files and conversation",
        RewindScope::Files => "files only",
        RewindScope::Conversation => "conversation only",
    }
}

/// The first line of `text`, at most `max` characters (with an ellipsis when cut).
fn first_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() <= max {
        return line.to_owned();
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// How long ago `at` was, shortly.
pub fn ago(now: UnixMillis, at: UnixMillis) -> String {
    let secs = (now.0 - at.0).max(0) / 1_000;
    match secs {
        0..60 => format!("{secs}s ago"),
        60..3_600 => format!("{}m ago", secs / 60),
        3_600..86_400 => format!("{}h ago", secs / 3_600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use manthan_agent_protocol::{Checkpoint, ItemId};

    use super::*;

    fn record(at: i64, turn: TurnId, files: usize) -> CheckpointRecord {
        CheckpointRecord {
            checkpoint: Checkpoint {
                id: CheckpointId::new_v7(),
                turn_id: turn,
                created_at: UnixMillis(at),
                through_item: ItemId::new_v7(),
                files: (0..files).map(|i| PathBuf::from(format!("f{i}"))).collect(),
            },
            commit: None,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn rewind_rows_are_newest_first_with_their_message() {
        let (t1, t2) = (TurnId::new_v7(), TurnId::new_v7());
        let list = [record(1_000, t1, 0), record(61_000, t2, 2)];
        let prompts = |t: TurnId| (t == t2).then(|| "fix the\nbug".to_owned());
        let mut p = Picker::rewind(&list, &prompts, UnixMillis(121_000));
        assert_eq!(p.rows[0].label, "fix the");
        assert_eq!(p.rows[0].detail, "1m ago, 2 files");
        assert_eq!(p.rows[1].label, "(a turn of this session)");
        assert_eq!(p.rows[1].detail, "2m ago, no file changes");
        assert!(p.keys().contains("files and conversation"));
        assert_eq!(p.key(key(KeyCode::Tab)), Choice::Open);
        assert!(p.keys().contains("conversation only"));
        p.key(key(KeyCode::Tab));
        p.key(key(KeyCode::Down));
        p.key(key(KeyCode::Down));
        p.key(key(KeyCode::Up));
        assert_eq!(
            p.key(key(KeyCode::Enter)),
            Choice::Rewind(list[0].checkpoint.id, RewindScope::Files)
        );
        // The last row goes back to before the oldest checkpoint's turn.
        assert_eq!(p.rows.len(), 3);
        assert!(p.rows[2].label.contains("before the first message"));
        p.key(key(KeyCode::Down));
        assert_eq!(
            p.key(key(KeyCode::Enter)),
            Choice::RewindBefore(list[0].checkpoint.id, RewindScope::Files)
        );
        assert_eq!(p.key(key(KeyCode::Esc)), Choice::Closed);
    }

    #[test]
    fn an_empty_list_closes_on_enter_and_long_lines_are_cut() {
        let mut p = Picker::rewind(&[], &|_| None, UnixMillis(0));
        assert_eq!(p.key(key(KeyCode::Down)), Choice::Open);
        assert_eq!(p.key(key(KeyCode::Enter)), Choice::Closed);
        assert_eq!(
            first_line(&"x".repeat(100), 10),
            format!("{}…", "x".repeat(9))
        );
        assert_eq!(ago(UnixMillis(0), UnixMillis(5_000)), "0s ago");
        assert_eq!(ago(UnixMillis(90_000_000), UnixMillis(0)), "1d ago");
    }

    #[test]
    fn the_list_scrolls_with_the_highlight() {
        let list: Vec<CheckpointRecord> = (0..20).map(|i| record(i, TurnId::new_v7(), 0)).collect();
        let mut p = Picker::rewind(&list, &|_| None, UnixMillis(0));
        assert_eq!(p.first_visible(), 0);
        p.key(key(KeyCode::PageDown));
        p.key(key(KeyCode::PageDown));
        assert_eq!(p.selected, 16);
        assert_eq!(p.first_visible(), 9);
        p.key(key(KeyCode::PageDown));
        assert_eq!(p.selected, 20);
        p.key(key(KeyCode::PageUp));
        assert_eq!(p.selected, 12);
    }
}
