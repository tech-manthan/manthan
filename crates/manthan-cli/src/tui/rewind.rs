//! `/rewind`: list the session's checkpoints, or put the files and/or the conversation back
//! to one of them.
//!
//! `/rewind` lists them, newest first and numbered from 1; `/rewind <n> [files|conversation|both]`
//! rewinds to number `n` (both by default); `/rewind first [scope]` goes back to before the
//! first turn the checkpoints cover (the oldest one's turn is undone too). Checkpoints exist when `[checkpoints] enabled` is
//! on; the agent takes one after every turn.

use manthan_agent_protocol::{RewindScope, UnixMillis};
use manthan_store::CheckpointRecord;

/// What `/rewind <args>` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// List the checkpoints.
    List,
    /// Rewind to the `n`th newest checkpoint (from 1).
    To {
        /// Position, newest first, from 1.
        n: usize,
        /// What to put back.
        scope: RewindScope,
    },
    /// Rewind to the state before the oldest checkpoint's turn.
    BeforeFirst {
        /// What to put back.
        scope: RewindScope,
    },
}

/// Parses the arguments of `/rewind`.
pub fn parse(arg: Option<&str>) -> Result<Request, String> {
    let Some(arg) = arg.map(str::trim).filter(|a| !a.is_empty()) else {
        return Ok(Request::List);
    };
    let mut words = arg.split_whitespace();
    let usage = "usage: /rewind [<n>|first [files|conversation|both]]";
    let first = words.next().unwrap_or_default();
    let n = if first == "first" {
        None
    } else {
        Some(
            first
                .parse::<usize>()
                .ok()
                .filter(|n| *n >= 1)
                .ok_or_else(|| usage.to_owned())?,
        )
    };
    let scope = match words.next() {
        None | Some("both") => RewindScope::Both,
        Some("files" | "code") => RewindScope::Files,
        Some("conversation" | "chat") => RewindScope::Conversation,
        Some(other) => return Err(format!("unknown scope {other:?}; {usage}")),
    };
    if words.next().is_some() {
        return Err(usage.to_owned());
    }
    Ok(match n {
        Some(n) => Request::To { n, scope },
        None => Request::BeforeFirst { scope },
    })
}

/// The checkpoint numbered `n` (newest first, from 1) of `list` (oldest first).
pub fn pick(list: &[CheckpointRecord], n: usize) -> Option<&CheckpointRecord> {
    list.len().checked_sub(n).and_then(|i| list.get(i))
}

/// How long ago `at` was, shortly.
fn ago(now: UnixMillis, at: UnixMillis) -> String {
    let secs = (now.0 - at.0).max(0) / 1_000;
    match secs {
        0..60 => format!("{secs}s ago"),
        60..3_600 => format!("{}m ago", secs / 60),
        3_600..86_400 => format!("{}h ago", secs / 3_600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

/// The lines `/rewind` shows for `list` (oldest first).
pub fn lines(list: &[CheckpointRecord], now: UnixMillis) -> Vec<String> {
    if list.is_empty() {
        return vec![
            "no checkpoints yet: they are taken after each turn when [checkpoints] enabled is on"
                .to_owned(),
        ];
    }
    let mut out = vec!["checkpoints (newest first):".to_owned()];
    for (n, record) in list.iter().rev().enumerate() {
        let c = &record.checkpoint;
        let files = match c.files.len() {
            0 => "no file changes".to_owned(),
            1 => format!("1 file: {}", c.files[0].display()),
            k => format!(
                "{k} files: {}{}",
                c.files
                    .iter()
                    .take(3)
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                if k > 3 { ", ..." } else { "" }
            ),
        };
        out.push(format!("  {}. {}, {files}", n + 1, ago(now, c.created_at)));
    }
    out.push(
        "/rewind <n> [files|conversation|both] goes back to the state after that turn".to_owned(),
    );
    out.push(
        "/rewind first [files|conversation|both] goes back to before the first turn".to_owned(),
    );
    out
}

/// The notice after a rewind (`before`: to the state before the checkpoint's turn).
pub fn done(scope: RewindScope, before: bool) -> &'static str {
    match (scope, before) {
        (RewindScope::Files, false) => "rewound the files; the conversation is unchanged",
        (RewindScope::Conversation, false) => {
            "rewound the conversation (the model no longer sees later turns); files unchanged"
        }
        (RewindScope::Both, false) => "rewound the files and the conversation",
        (RewindScope::Files, true) => {
            "rewound the files to before that turn; the conversation is unchanged"
        }
        (RewindScope::Conversation, true) => {
            "rewound the conversation to before that turn; files unchanged"
        }
        (RewindScope::Both, true) => "rewound the files and the conversation to before that turn",
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use manthan_agent_protocol::{Checkpoint, CheckpointId, ItemId, TurnId};

    use super::*;

    fn record(at: i64, files: &[&str]) -> CheckpointRecord {
        CheckpointRecord {
            checkpoint: Checkpoint {
                id: CheckpointId::new_v7(),
                turn_id: TurnId::new_v7(),
                created_at: UnixMillis(at),
                through_item: ItemId::new_v7(),
                files: files.iter().map(PathBuf::from).collect(),
            },
            commit: None,
        }
    }

    #[test]
    fn arguments_parse() {
        assert_eq!(parse(None), Ok(Request::List));
        assert_eq!(parse(Some("  ")), Ok(Request::List));
        assert_eq!(
            parse(Some("2")),
            Ok(Request::To {
                n: 2,
                scope: RewindScope::Both
            })
        );
        assert_eq!(
            parse(Some("1 files")),
            Ok(Request::To {
                n: 1,
                scope: RewindScope::Files
            })
        );
        assert_eq!(
            parse(Some("3 conversation")),
            Ok(Request::To {
                n: 3,
                scope: RewindScope::Conversation
            })
        );
        assert_eq!(
            parse(Some("first files")),
            Ok(Request::BeforeFirst {
                scope: RewindScope::Files
            })
        );
        assert_eq!(
            parse(Some("first")),
            Ok(Request::BeforeFirst {
                scope: RewindScope::Both
            })
        );
        assert!(done(RewindScope::Both, true).contains("before"));
        assert!(!done(RewindScope::Both, false).contains("before"));
        for bad in ["0", "x", "-1", "1 everything", "1 files more", "first x"] {
            assert!(parse(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn numbering_is_newest_first() {
        let list = [record(1, &[]), record(2, &[]), record(3, &[])];
        assert_eq!(pick(&list, 1).unwrap().checkpoint.created_at, UnixMillis(3));
        assert_eq!(pick(&list, 3).unwrap().checkpoint.created_at, UnixMillis(1));
        assert!(pick(&list, 4).is_none());
        assert!(pick(&[], 1).is_none());
    }

    #[test]
    fn lines_list_files_and_ages() {
        let now = UnixMillis(10_000_000);
        let list = [
            record(now.0 - 7_200_000, &["a.rs", "b.rs", "c.rs", "d.rs"]),
            record(now.0 - 5_000, &["src/x.rs"]),
        ];
        let out = lines(&list, now);
        assert_eq!(out[1], "  1. 5s ago, 1 file: src/x.rs");
        assert_eq!(out[2], "  2. 2h ago, 4 files: a.rs, b.rs, c.rs, ...");
        assert!(lines(&[], now)[0].starts_with("no checkpoints yet"));
    }
}
