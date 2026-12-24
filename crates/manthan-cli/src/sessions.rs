//! `manthan sessions list|search` and the session lines `/resume` shows.

use manthan_agent_protocol::UnixMillis;
use manthan_store::{ProjectKey, SessionFilter, SessionMeta, SessionStore};

use crate::CliError;
use crate::config::model_label;

/// One line per session: id, age, turns, model, title.
pub fn line(meta: &SessionMeta, now: UnixMillis) -> String {
    format!(
        "{}  {:>8}  {:>3} turns  {}  {}",
        meta.id,
        age(now, meta.updated_at),
        meta.turn_count,
        model_label(&meta.model),
        meta.title.as_deref().unwrap_or("(untitled)")
    )
}

/// "5m ago" style age.
pub fn age(now: UnixMillis, then: UnixMillis) -> String {
    let secs = (now.0 - then.0).max(0) / 1000;
    match secs {
        s if s < 60 => format!("{s}s ago"),
        s if s < 3_600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3_600),
        s => format!("{}d ago", s / 86_400),
    }
}

/// Sessions of `project` (or all), newest first.
pub async fn list(
    store: &dyn SessionStore,
    project: Option<ProjectKey>,
    limit: u32,
) -> Result<Vec<SessionMeta>, CliError> {
    Ok(store
        .list(SessionFilter {
            project,
            updated_before: None,
            limit,
        })
        .await?)
}

/// Search lines: session line plus the snippet.
pub async fn search(
    store: &dyn SessionStore,
    query: &str,
    project: Option<ProjectKey>,
    now: UnixMillis,
) -> Result<Vec<String>, CliError> {
    let hits = store
        .search(
            query,
            SessionFilter {
                project,
                updated_before: None,
                limit: 50,
            },
        )
        .await?;
    Ok(hits
        .iter()
        .map(|hit| format!("{}\n    {}", line(&hit.session, now), hit.snippet.trim()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_well() {
        let now = UnixMillis(10_000_000);
        for (then, text) in [
            (9_990_000, "10s ago"),
            (9_700_000, "5m ago"),
            (2_000_000, "2h ago"),
            (now.0 - 3 * 86_400_000, "3d ago"),
            (now.0 + 5, "0s ago"),
        ] {
            assert_eq!(age(now, UnixMillis(then)), text);
        }
    }
}
