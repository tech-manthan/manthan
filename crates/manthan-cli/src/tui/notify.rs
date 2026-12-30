//! The notification when a long turn ends (`ui.notify_after_secs`): the terminal bell, and a
//! desktop notification through the terminal's escape sequences (OSC 9, which iTerm2, kitty,
//! WezTerm, Ghostty and Windows Terminal show; OSC 777, which rxvt-style terminals show).
//! Terminals that know neither ignore them.

use std::time::Duration;

/// Whether a turn that took `took` should notify with the threshold `after_secs` (0: never).
pub fn due(after_secs: u64, took: Duration) -> bool {
    after_secs > 0 && took >= Duration::from_secs(after_secs)
}

/// The bytes to write: the bell and both notification sequences, with `body` stripped of
/// anything that could end the sequence early.
pub fn sequence(title: &str, body: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_control() && *c != ';')
            .take(200)
            .collect()
    };
    let (title, body) = (clean(title), clean(body));
    format!("\u{7}\u{1b}]9;{title}: {body}\u{7}\u{1b}]777;notify;{title};{body}\u{7}")
}

/// What the notification says about a turn that ended `status` after `took`.
pub fn body(status: manthan_agent_protocol::TurnStatus, took: Duration) -> String {
    use manthan_agent_protocol::TurnStatus;
    let what = match status {
        TurnStatus::Failed => "failed",
        TurnStatus::Interrupted => "was interrupted",
        _ => "finished",
    };
    format!("the turn {what} after {}s", took.as_secs())
}

#[cfg(test)]
mod tests {
    use manthan_agent_protocol::TurnStatus;

    use super::*;

    #[test]
    fn only_long_turns_notify() {
        assert!(!due(0, Duration::from_secs(999)));
        assert!(!due(30, Duration::from_secs(29)));
        assert!(due(30, Duration::from_secs(30)));
    }

    #[test]
    fn the_sequence_cannot_be_broken_out_of() {
        let s = sequence("Manthan", "done;\u{7}\u{1b}]0;evil");
        assert_eq!(
            s,
            "\u{7}\u{1b}]9;Manthan: done]0evil\u{7}\u{1b}]777;notify;Manthan;done]0evil\u{7}"
        );
        assert_eq!(
            body(TurnStatus::Completed, Duration::from_secs(42)),
            "the turn finished after 42s"
        );
        assert!(body(TurnStatus::Failed, Duration::ZERO).contains("failed"));
    }
}
