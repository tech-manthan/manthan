//! Stored threads as the protocol shows them: a session row as a [`Thread`], a transcript as
//! [`Turn`]s (`thread/list`, `thread/read`).

use manthan_agent_protocol::{Thread, Turn, TurnStatus, Usage};
use manthan_store::{SessionMeta, TranscriptEntry};

/// A session index row as a thread.
#[must_use]
pub fn thread_of(meta: &SessionMeta) -> Thread {
    Thread {
        id: meta.id,
        created_at: meta.created_at,
        updated_at: meta.updated_at,
        project_root: meta.project_root.clone(),
        cwd: meta.cwd.clone(),
        title: meta.title.clone(),
        model: meta.model.clone(),
        mode: meta.mode,
        forked_from: meta.forked_from.clone(),
    }
}

/// The turns of a transcript, each with its items. A turn without its `turn_completed` line
/// (still running, or cut short by a crash) is `in_progress`. Items outside any turn (none in
/// transcripts the core writes) go to the turn they name if it is known, else are dropped.
#[must_use]
pub fn turns_of(thread: &Thread, entries: Vec<TranscriptEntry>) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for entry in entries {
        match entry {
            TranscriptEntry::TurnStarted { turn_id, model, at } => turns.push(Turn {
                id: turn_id,
                thread_id: thread.id,
                started_at: at,
                completed_at: None,
                status: TurnStatus::InProgress,
                model,
                items: Vec::new(),
                usage: Usage::default(),
                error: None,
            }),
            TranscriptEntry::Item { item } => {
                if let Some(turn) = turns.iter_mut().rev().find(|t| t.id == item.turn_id) {
                    turn.items.push(item);
                }
            }
            TranscriptEntry::TurnCompleted {
                turn_id,
                status,
                usage,
                error,
                at,
                ..
            } => {
                if let Some(turn) = turns.iter_mut().rev().find(|t| t.id == turn_id) {
                    turn.status = status;
                    turn.usage = usage;
                    turn.error = error;
                    turn.completed_at = Some(at);
                }
            }
            // The header and mode changes are in the thread itself.
            _ => {}
        }
    }
    turns
}

#[cfg(test)]
mod tests {
    use manthan_agent_protocol::{
        AgentError, AgentErrorCode, Item, ItemKind, ModelRef, PermissionMode, ThreadId, TurnId,
        UnixMillis,
    };

    use super::*;

    fn thread() -> Thread {
        Thread {
            id: ThreadId::new_v7(),
            created_at: UnixMillis(1),
            updated_at: UnixMillis(2),
            project_root: "/p".into(),
            cwd: "/p".into(),
            title: None,
            model: model(),
            mode: PermissionMode::Default,
            forked_from: None,
        }
    }

    fn model() -> ModelRef {
        ModelRef {
            provider: "p".into(),
            model: "m".into(),
        }
    }

    fn item(turn: TurnId, text: &str) -> TranscriptEntry {
        TranscriptEntry::Item {
            item: Item {
                id: manthan_agent_protocol::ItemId::new_v7(),
                turn_id: turn,
                created_at: UnixMillis(3),
                kind: ItemKind::AssistantText {
                    text: text.to_owned(),
                },
            },
        }
    }

    #[test]
    fn groups_items_by_turn_and_keeps_open_turns() {
        let t = thread();
        let (a, b, stray) = (TurnId::new_v7(), TurnId::new_v7(), TurnId::new_v7());
        let entries = vec![
            TranscriptEntry::Thread { thread: t.clone() },
            TranscriptEntry::TurnStarted {
                turn_id: a,
                model: model(),
                at: UnixMillis(10),
            },
            item(a, "one"),
            item(stray, "lost"),
            TranscriptEntry::TurnCompleted {
                turn_id: a,
                status: TurnStatus::Failed,
                usage: Usage {
                    input_tokens: 4,
                    ..Usage::default()
                },
                error: Some(AgentError {
                    code: AgentErrorCode::ProviderUnavailable,
                    message: "down".into(),
                }),
                context: None,
                at: UnixMillis(20),
            },
            TranscriptEntry::ModeChanged {
                mode: PermissionMode::Plan,
                at: UnixMillis(21),
            },
            TranscriptEntry::TurnStarted {
                turn_id: b,
                model: model(),
                at: UnixMillis(30),
            },
            item(b, "two"),
        ];
        let turns = turns_of(&t, entries);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].status, TurnStatus::Failed);
        assert_eq!(turns[0].completed_at, Some(UnixMillis(20)));
        assert_eq!(turns[0].usage.input_tokens, 4);
        assert_eq!(turns[0].items.len(), 1);
        assert!(turns[0].error.is_some());
        assert_eq!(turns[1].status, TurnStatus::InProgress);
        assert_eq!(turns[1].completed_at, None);
        assert_eq!(turns[1].items.len(), 1);
        assert!(turns.iter().all(|turn| turn.thread_id == t.id));
    }

    #[test]
    fn an_empty_transcript_has_no_turns() {
        assert_eq!(turns_of(&thread(), Vec::new()), Vec::new());
    }
}
