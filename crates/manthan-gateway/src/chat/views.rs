//! Rows as the API shows them.

use manthan_db as db;
use manthan_protocol::ids::{
    ArtifactId, ConversationId, FileId, MemoryId, MessageId, OrgId, ProjectId, ShareId, UserId,
};
use manthan_protocol::manthan::TokenTotals;
use manthan_protocol::manthan::chat::{
    Artifact, ArtifactKind, ChatRole, Conversation, MemoryItem, MemorySource, MessageState,
    Project, Share, ShareVisibility, StoredMessage,
};
use manthan_protocol::time::UnixMillis;
use serde_json::Value;

pub(crate) fn conversation(row: &db::ConversationRow, with_author: bool) -> Conversation {
    Conversation {
        id: ConversationId::from_uuid(row.id),
        user_id: with_author.then(|| UserId::from_uuid(row.user_id)),
        object: "conversation".to_owned(),
        title: row.title.clone(),
        model: row.model.clone(),
        project_id: row.project_id.map(ProjectId::from_uuid),
        org_id: row.org_id.map(OrgId::from_uuid),
        pinned: row.pinned,
        archived: row.archived_at.is_some(),
        current_leaf_id: row.current_leaf_id.map(MessageId::from_uuid),
        created_at: row.created_at.as_secs(),
        updated_at: row.updated_at.as_secs(),
    }
}

pub(crate) const fn role(r: db::MessageRole) -> ChatRole {
    match r {
        db::MessageRole::System => ChatRole::System,
        db::MessageRole::User => ChatRole::User,
        db::MessageRole::Assistant => ChatRole::Assistant,
        db::MessageRole::Tool => ChatRole::Tool,
    }
}

pub(crate) const fn state(s: db::MessageStatus) -> MessageState {
    match s {
        db::MessageStatus::Complete => MessageState::Complete,
        db::MessageStatus::Streaming => MessageState::Streaming,
        db::MessageStatus::Stopped => MessageState::Stopped,
        db::MessageStatus::Error => MessageState::Error,
    }
}

pub(crate) fn message(row: &db::MessageRow) -> StoredMessage {
    let content = match &row.content {
        Value::Array(parts) => parts.clone(),
        other => vec![other.clone()],
    };
    let usage = (row.role == db::MessageRole::Assistant).then(|| TokenTotals {
        prompt_tokens: u64::from(row.prompt_tokens),
        completion_tokens: u64::from(row.completion_tokens),
        total_tokens: u64::from(row.prompt_tokens) + u64::from(row.completion_tokens),
    });
    StoredMessage {
        id: MessageId::from_uuid(row.id),
        object: "conversation.message".to_owned(),
        parent_id: row.parent_id.map(MessageId::from_uuid),
        role: role(row.role),
        content,
        model: row.model.clone(),
        status: match (row.status, row.finish_reason.as_deref()) {
            (db::MessageStatus::Complete, Some("length")) => MessageState::Truncated,
            (db::MessageStatus::Complete, Some("content_filter")) => MessageState::Filtered,
            (s, _) => state(s),
        },
        error: row.error_code.clone(),
        finish_reason: row.finish_reason.clone(),
        usage,
        created_at: row.created_at.as_secs(),
    }
}

pub(crate) const fn artifact_kind(k: db::ArtifactKind) -> ArtifactKind {
    match k {
        db::ArtifactKind::Code => ArtifactKind::Code,
        db::ArtifactKind::Document => ArtifactKind::Document,
        db::ArtifactKind::Html => ArtifactKind::Html,
        db::ArtifactKind::Svg => ArtifactKind::Svg,
        db::ArtifactKind::Diagram => ArtifactKind::Diagram,
    }
}

pub(crate) fn artifact(row: &db::ArtifactRow) -> Artifact {
    Artifact {
        id: ArtifactId::from_uuid(row.id),
        object: "artifact".to_owned(),
        conversation_id: ConversationId::from_uuid(row.conversation_id),
        message_id: MessageId::from_uuid(row.message_id),
        key: row.artifact_key.clone(),
        version: row.version,
        kind: artifact_kind(row.kind),
        title: row.title.clone(),
        language: (!row.language.is_empty()).then(|| row.language.clone()),
        content: row.content.clone(),
        created_at: row.created_at.as_secs(),
    }
}

pub(crate) fn project(row: &db::ProjectRow, files: &[uuid::Uuid]) -> Project {
    Project {
        id: ProjectId::from_uuid(row.id),
        object: "project".to_owned(),
        name: row.name.clone(),
        instructions: row.instructions.clone(),
        org_id: row.org_id.map(OrgId::from_uuid),
        file_ids: files.iter().copied().map(FileId::from_uuid).collect(),
        created_at: row.created_at.as_secs(),
        updated_at: row.updated_at.as_secs(),
    }
}

pub(crate) const fn visibility(v: db::ShareVisibility) -> ShareVisibility {
    match v {
        db::ShareVisibility::Org => ShareVisibility::Org,
        db::ShareVisibility::Public => ShareVisibility::Public,
    }
}

pub(crate) fn share(row: &db::ShareLinkRow) -> Share {
    Share {
        id: ShareId::from_uuid(row.id),
        object: "share".to_owned(),
        conversation_id: ConversationId::from_uuid(row.conversation_id),
        visibility: visibility(row.visibility),
        org_id: row.org_id.map(OrgId::from_uuid),
        upto_message_id: MessageId::from_uuid(row.upto_message_id),
        show_name: row.show_name,
        created_at: row.created_at.as_secs(),
        revoked_at: row.revoked_at.map(UnixMillis::as_secs),
    }
}

pub(crate) fn memory(row: &db::MemoryItemRow) -> MemoryItem {
    MemoryItem {
        id: MemoryId::from_uuid(row.id),
        object: "memory".to_owned(),
        content: row.content.clone(),
        source: match row.source {
            db::MemorySource::User => MemorySource::User,
            db::MemorySource::Assistant => MemorySource::Assistant,
        },
        created_at: row.created_at.as_secs(),
    }
}

/// The text parts of stored content, joined.
pub(crate) fn plain_text(content: &Value) -> String {
    let mut out = String::new();
    if let Value::Array(parts) = content {
        for part in parts {
            if part.get("type").and_then(Value::as_str) == Some("text")
                && let Some(t) = part.get("text").and_then(Value::as_str)
            {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(t);
            }
        }
    }
    out
}

/// The path from the first message to `leaf`, oldest first.
pub(crate) fn path_to(messages: &[db::MessageRow], leaf: uuid::Uuid) -> Vec<db::MessageRow> {
    let by_id: std::collections::HashMap<uuid::Uuid, &db::MessageRow> =
        messages.iter().map(|m| (m.id, m)).collect();
    let mut path = Vec::new();
    let mut next = Some(leaf);
    while let Some(id) = next {
        let Some(m) = by_id.get(&id) else { break };
        path.push((*m).clone());
        next = m.parent_id;
        if path.len() > messages.len() {
            break;
        }
    }
    path.reverse();
    path
}

/// An artifact found in an answer.
pub(crate) struct Found {
    pub(crate) key: String,
    pub(crate) kind: db::ArtifactKind,
    pub(crate) title: String,
    pub(crate) language: String,
    pub(crate) content: String,
}

/// Lines a code block needs to open in the side panel.
const ARTIFACT_LINES: usize = 12;

/// The fenced code blocks of an answer that are artifacts: HTML, SVG and Mermaid of any size,
/// other code and Markdown documents from [`ARTIFACT_LINES`] lines. The key is the language and
/// the block's number among all blocks of that language in the answer, so a later answer that
/// rewrites the same block makes its next version.
pub(crate) fn artifacts_in(text: &str) -> Vec<Found> {
    let mut found = Vec::new();
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let Some(info) = trimmed.strip_prefix("```") else {
            continue;
        };
        let language = info
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut body = Vec::new();
        for inner in lines.by_ref() {
            if inner.trim_start().starts_with("```") {
                break;
            }
            body.push(inner);
        }
        let kind = match language.as_str() {
            "html" => db::ArtifactKind::Html,
            "svg" => db::ArtifactKind::Svg,
            "mermaid" => db::ArtifactKind::Diagram,
            "markdown" | "md" => db::ArtifactKind::Document,
            _ => db::ArtifactKind::Code,
        };
        let always = matches!(
            kind,
            db::ArtifactKind::Html | db::ArtifactKind::Svg | db::ArtifactKind::Diagram
        );
        let lang = if language.is_empty() {
            "text".to_owned()
        } else {
            language.clone()
        };
        // Every block counts, so the chat page finds the block by language and number.
        let n = counts.entry(lang.clone()).or_default();
        *n += 1;
        if body.is_empty() || (!always && body.len() < ARTIFACT_LINES) {
            continue;
        }
        found.push(Found {
            key: format!("{lang}-{n}"),
            kind,
            title: match kind {
                db::ArtifactKind::Html => "Page".to_owned(),
                db::ArtifactKind::Svg => "Image".to_owned(),
                db::ArtifactKind::Diagram => "Diagram".to_owned(),
                db::ArtifactKind::Document => "Document".to_owned(),
                db::ArtifactKind::Code => format!("{lang} code"),
            },
            language: lang,
            content: body.join("\n"),
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_code_and_pages_become_artifacts() {
        let long = "let x = 1;\n".repeat(15);
        let text = format!(
            "Here:\n```rust\n{long}```\nshort:\n```rust\nfn a() {{}}\n```\n```html\n<p>hi</p>\n```\n"
        );
        let found = artifacts_in(&text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].key, "rust-1");
        assert_eq!(found[0].kind, db::ArtifactKind::Code);
        assert_eq!(found[1].key, "html-1");
        // The short Rust block was the second Rust block.
        assert!(found.iter().all(|f| f.key != "rust-2"));
        assert_eq!(found[1].content, "<p>hi</p>");
    }
}
