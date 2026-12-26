//! What every `ConversationRepo` must do, and the org reads of files. Run by `suite!` on the
//! in-memory fakes, SQLite and Postgres.

use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use uuid::Uuid;

use super::suite::{FIRST, T0, at, user};
use crate::chat::*;
use crate::files::{FilePurpose, FileRow, FileStatus};
use crate::repo::{RepoError, Repos};
use crate::rows::PageReq;
use crate::tenancy::{MembershipSource, NewMembership, NewOrganization, OrgRole};

async fn org(r: &Repos, slug: &str, owner: Uuid) -> Uuid {
    let id = Uuid::now_v7();
    let new = NewOrganization {
        id,
        slug: slug.to_owned(),
        display_name: slug.to_owned(),
        plan_id: None,
        created_by: None,
        created_at: T0,
    };
    let owner = NewMembership {
        id: Uuid::now_v7(),
        org_id: id,
        user_id: owner,
        role: OrgRole::Owner,
        source: MembershipSource::Manual,
        created_at: T0,
    };
    r.orgs.create(new, owner).await.unwrap();
    id
}

fn conversation(user_id: Uuid, org_id: Option<Uuid>, title: &str, ms: i64) -> ConversationRow {
    ConversationRow {
        id: Uuid::now_v7(),
        user_id,
        org_id,
        project_id: None,
        title: title.to_owned(),
        model: "m".to_owned(),
        instructions: String::new(),
        pinned: false,
        archived_at: None,
        current_leaf_id: None,
        created_at: at(ms),
        updated_at: at(ms),
    }
}

fn message(conversation_id: Uuid, parent_id: Option<Uuid>, text: &str, ms: i64) -> MessageRow {
    MessageRow {
        id: Uuid::now_v7(),
        conversation_id,
        parent_id,
        role: MessageRole::User,
        content: json!([{"type": "text", "text": text}]),
        model: None,
        status: MessageStatus::Complete,
        error_code: None,
        prompt_tokens: 0,
        completion_tokens: 0,
        finish_reason: None,
        created_at: at(ms),
    }
}

fn file(user_id: Uuid, org_id: Option<Uuid>) -> FileRow {
    let id = Uuid::now_v7();
    FileRow {
        id,
        user_id,
        org_id,
        purpose: FilePurpose::Project,
        filename: "notes.md".to_owned(),
        media_type: "text/markdown".to_owned(),
        bytes: 5,
        sha256: "b".repeat(64),
        storage_key: id.to_string(),
        status: FileStatus::Uploaded,
        created_at: T0,
        expires_at: None,
    }
}

fn ids(rows: &[ConversationRow]) -> Vec<Uuid> {
    rows.iter().map(|c| c.id).collect()
}

pub async fn chats_belong_to_their_owner_or_their_org(r: Repos) {
    let (ann, bob) = (user(&r, "ann@x").await, user(&r, "bob@x").await);
    let acme = org(&r, "acme", ann).await;
    let beta = org(&r, "beta", bob).await;
    let mine = r
        .chat
        .create_conversation(conversation(ann, None, "personal", 1))
        .await
        .unwrap();
    let in_acme = r
        .chat
        .create_conversation(conversation(ann, Some(acme), "in acme", 2))
        .await
        .unwrap();
    let bobs = r
        .chat
        .create_conversation(conversation(bob, Some(acme), "bob in acme", 3))
        .await
        .unwrap();
    let in_beta = r
        .chat
        .create_conversation(conversation(bob, Some(beta), "beta", 4))
        .await
        .unwrap();

    let owner = Reader::Owner(ann);
    assert_eq!(r.chat.conversation(owner, mine.id).await.unwrap(), mine);
    assert_eq!(
        r.chat.conversation(Reader::Owner(bob), mine.id).await,
        Err(RepoError::NotFound)
    );
    // The org reads every row made in it, and none of another org or personal ones.
    let acme_reader = Reader::Org(acme);
    assert_eq!(
        r.chat.conversation(acme_reader, bobs.id).await.unwrap(),
        bobs
    );
    assert_eq!(
        r.chat.conversation(acme_reader, in_beta.id).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.chat.conversation(acme_reader, mine.id).await,
        Err(RepoError::NotFound)
    );

    let personal = ConversationFilter::default();
    let page = r.chat.list(owner, personal.clone(), FIRST).await.unwrap();
    assert_eq!(ids(&page.items), vec![mine.id], "personal rows only");
    let scoped = ConversationFilter {
        org_id: Some(acme),
        ..ConversationFilter::default()
    };
    let page = r.chat.list(owner, scoped.clone(), FIRST).await.unwrap();
    assert_eq!(ids(&page.items), vec![in_acme.id]);
    let page = r.chat.list(acme_reader, personal, FIRST).await.unwrap();
    assert_eq!(
        ids(&page.items),
        vec![bobs.id, in_acme.id],
        "all members, newest first"
    );

    // Only the owner writes.
    let rename = ConversationPatch {
        title: Some("x".to_owned()),
        ..ConversationPatch::default()
    };
    assert_eq!(
        r.chat
            .update_conversation(bob, in_acme.id, rename.clone(), at(9))
            .await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.chat.delete_conversation(bob, in_acme.id).await,
        Err(RepoError::NotFound)
    );

    // Deleting all personal chats keeps the org's.
    assert_eq!(r.chat.delete_personal_conversations(ann).await.unwrap(), 1);
    assert_eq!(
        r.chat.conversation(owner, mine.id).await,
        Err(RepoError::NotFound)
    );
    assert!(r.chat.conversation(owner, in_acme.id).await.is_ok());

    // Org reads of files.
    let f = r.files.create(file(bob, Some(acme))).await.unwrap();
    let g = r.files.create(file(bob, None)).await.unwrap();
    assert_eq!(r.files.org_get(acme, f.id).await.unwrap(), f);
    assert_eq!(r.files.org_get(beta, f.id).await, Err(RepoError::NotFound));
    assert_eq!(r.files.org_get(acme, g.id).await, Err(RepoError::NotFound));
    let listed = r.files.org_list(acme, None, FIRST).await.unwrap();
    assert_eq!(listed.items, vec![f]);
}

pub async fn messages_form_a_tree_and_finish_once(r: Repos) {
    let ann = user(&r, "ann@x").await;
    let c = r
        .chat
        .create_conversation(conversation(ann, None, "t", 1))
        .await
        .unwrap();
    let other = r
        .chat
        .create_conversation(conversation(ann, None, "u", 1))
        .await
        .unwrap();
    let q = r
        .chat
        .append_message(ann, message(c.id, None, "question", 2))
        .await
        .unwrap();
    let mut answer = message(c.id, Some(q.id), "", 3);
    answer.role = MessageRole::Assistant;
    answer.status = MessageStatus::Streaming;
    answer.content = json!([]);
    let answer = r.chat.append_message(ann, answer).await.unwrap();
    let now = r.chat.conversation(Reader::Owner(ann), c.id).await.unwrap();
    assert_eq!(now.current_leaf_id, Some(answer.id));
    assert_eq!(now.updated_at, at(3));

    // A parent of another conversation, or another owner, is refused.
    assert!(matches!(
        r.chat
            .append_message(ann, message(other.id, Some(q.id), "x", 4))
            .await,
        Err(RepoError::ForeignKey(_))
    ));
    let bob = user(&r, "bob@x").await;
    assert_eq!(
        r.chat
            .append_message(bob, message(c.id, Some(q.id), "x", 4))
            .await,
        Err(RepoError::NotFound)
    );

    let finish = MessageFinish {
        content: json!([{"type": "text", "text": "an answer"}]),
        status: MessageStatus::Complete,
        error_code: None,
        prompt_tokens: 7,
        completion_tokens: 3,
        finish_reason: Some("length".into()),
    };
    let done = r
        .chat
        .finish_message(ann, answer.id, finish.clone())
        .await
        .unwrap();
    assert_eq!(done.status, MessageStatus::Complete);
    assert_eq!((done.prompt_tokens, done.completion_tokens), (7, 3));
    assert_eq!(done.finish_reason.as_deref(), Some("length"));
    assert_eq!(
        r.chat.finish_message(ann, answer.id, finish).await,
        Err(RepoError::Conflict("finished"))
    );

    // An edit is a sibling of the question; the leaf can move back to the first branch.
    let edit = r
        .chat
        .append_message(ann, message(c.id, None, "question, again", 5))
        .await
        .unwrap();
    let all = r.chat.messages(Reader::Owner(ann), c.id).await.unwrap();
    assert_eq!(
        all.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![q.id, answer.id, edit.id]
    );
    let back = ConversationPatch {
        current_leaf_id: Some(answer.id),
        ..ConversationPatch::default()
    };
    let moved = r
        .chat
        .update_conversation(ann, c.id, back, at(6))
        .await
        .unwrap();
    assert_eq!(moved.current_leaf_id, Some(answer.id));
    let elsewhere = ConversationPatch {
        current_leaf_id: Some(Uuid::now_v7()),
        ..ConversationPatch::default()
    };
    assert!(matches!(
        r.chat
            .update_conversation(ann, c.id, elsewhere, at(6))
            .await,
        Err(RepoError::ForeignKey(_))
    ));

    // A stream left open by a crash is closed as an error.
    let mut open = message(c.id, Some(edit.id), "", 7);
    open.role = MessageRole::Assistant;
    open.status = MessageStatus::Streaming;
    let open = r.chat.append_message(ann, open).await.unwrap();
    assert_eq!(r.chat.stop_stale_streams(at(7)).await.unwrap(), 0);
    assert_eq!(r.chat.stop_stale_streams(at(8)).await.unwrap(), 1);
    let all = r.chat.messages(Reader::Owner(ann), c.id).await.unwrap();
    let closed = all.iter().find(|m| m.id == open.id).unwrap();
    assert_eq!(closed.status, MessageStatus::Error);
    assert_eq!(closed.error_code.as_deref(), Some("shutting_down"));
}

pub async fn lists_pin_first_page_and_search_literally(r: Repos) {
    let ann = user(&r, "ann@x").await;
    let mut made = Vec::new();
    for (i, title) in ["alpha", "beta 100%", "gamma", "delta"].iter().enumerate() {
        let ms = i64::try_from(i).unwrap() + 1;
        made.push(
            r.chat
                .create_conversation(conversation(ann, None, title, ms))
                .await
                .unwrap(),
        );
    }
    r.chat
        .append_message(ann, message(made[0].id, None, "Needle with \"quotes\"", 1))
        .await
        .unwrap();
    let pin = ConversationPatch {
        pinned: Some(true),
        ..ConversationPatch::default()
    };
    // `updated_at` stays below the others' so only the pin puts it first.
    r.chat
        .update_conversation(ann, made[1].id, pin, at(0))
        .await
        .unwrap();
    let owner = Reader::Owner(ann);
    let all = ConversationFilter::default();
    let page = r.chat.list(owner, all.clone(), FIRST).await.unwrap();
    assert_eq!(
        ids(&page.items),
        vec![made[1].id, made[3].id, made[2].id, made[0].id]
    );
    let two = PageReq {
        limit: 2,
        after: None,
    };
    let first = r.chat.list(owner, all.clone(), two).await.unwrap();
    assert!(first.has_more);
    let next = PageReq {
        limit: 2,
        after: first.items.last().map(|c| c.id),
    };
    let second = r.chat.list(owner, all.clone(), next).await.unwrap();
    assert_eq!(ids(&second.items), vec![made[2].id, made[0].id]);
    assert!(!second.has_more);

    let search = |q: &str| ConversationFilter {
        q: Some(q.to_owned()),
        ..ConversationFilter::default()
    };
    let hit = r.chat.list(owner, search("NEEDLE"), FIRST).await.unwrap();
    assert_eq!(ids(&hit.items), vec![made[0].id], "message text, any case");
    let hit = r
        .chat
        .list(owner, search("\"quotes\""), FIRST)
        .await
        .unwrap();
    assert_eq!(ids(&hit.items), vec![made[0].id], "quotes as written");
    let hit = r.chat.list(owner, search("100%"), FIRST).await.unwrap();
    assert_eq!(ids(&hit.items), vec![made[1].id]);
    let hit = r.chat.list(owner, search("%"), FIRST).await.unwrap();
    assert_eq!(ids(&hit.items), vec![made[1].id], "% is literal");
    let hit = r.chat.list(owner, search("_"), FIRST).await.unwrap();
    assert_eq!(hit.items, vec![], "_ is literal");

    let archive = ConversationPatch {
        archived_at: Some(Some(at(9))),
        ..ConversationPatch::default()
    };
    r.chat
        .update_conversation(ann, made[2].id, archive, at(9))
        .await
        .unwrap();
    let archived = ConversationFilter {
        archived: true,
        ..ConversationFilter::default()
    };
    let page = r.chat.list(owner, archived, FIRST).await.unwrap();
    assert_eq!(ids(&page.items), vec![made[2].id]);
    let pinned = ConversationFilter {
        pinned_only: true,
        ..ConversationFilter::default()
    };
    let page = r.chat.list(owner, pinned, FIRST).await.unwrap();
    assert_eq!(ids(&page.items), vec![made[1].id]);

    // Retention deletes what was not changed since the cut-off, with its messages.
    assert_eq!(r.chat.delete_older_than(at(2)).await.unwrap(), 2);
    let page = r.chat.list(owner, all, FIRST).await.unwrap();
    assert_eq!(ids(&page.items), vec![made[3].id]);
}

#[allow(clippy::too_many_lines)] // One walk through the smaller tables.
pub async fn projects_artifacts_shares_memory_and_settings(r: Repos) {
    let (ann, bob) = (user(&r, "ann@x").await, user(&r, "bob@x").await);
    let project = ProjectRow {
        id: Uuid::now_v7(),
        user_id: ann,
        org_id: None,
        name: "Docs".to_owned(),
        instructions: "Be brief.".to_owned(),
        archived_at: None,
        created_at: T0,
        updated_at: T0,
    };
    let project = r.chat.create_project(project).await.unwrap();
    let owner = Reader::Owner(ann);
    assert_eq!(
        r.chat.projects(owner, None, false).await.unwrap(),
        vec![project.clone()]
    );
    assert_eq!(
        r.chat.project(Reader::Owner(bob), project.id).await,
        Err(RepoError::NotFound)
    );
    let patch = ProjectPatch {
        name: Some("API docs".to_owned()),
        ..ProjectPatch::default()
    };
    let renamed = r
        .chat
        .update_project(ann, project.id, patch, at(1))
        .await
        .unwrap();
    assert_eq!(renamed.name, "API docs");
    assert_eq!(renamed.instructions, "Be brief.");

    let mine = r.files.create(file(ann, None)).await.unwrap();
    let theirs = r.files.create(file(bob, None)).await.unwrap();
    r.chat
        .add_project_file(ann, project.id, mine.id, at(1))
        .await
        .unwrap();
    // Adding twice is fine; someone else's file is not found.
    r.chat
        .add_project_file(ann, project.id, mine.id, at(1))
        .await
        .unwrap();
    assert_eq!(
        r.chat
            .add_project_file(ann, project.id, theirs.id, at(1))
            .await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.chat.project_files(owner, project.id).await.unwrap(),
        vec![mine.id]
    );

    let mut c = conversation(ann, None, "in a project", 2);
    c.project_id = Some(project.id);
    let c = r.chat.create_conversation(c).await.unwrap();
    let mut foreign = conversation(bob, None, "not my project", 2);
    foreign.project_id = Some(project.id);
    assert!(matches!(
        r.chat.create_conversation(foreign).await,
        Err(RepoError::ForeignKey(_))
    ));
    let q = r
        .chat
        .append_message(ann, message(c.id, None, "one", 3))
        .await
        .unwrap();
    let a = r
        .chat
        .append_message(ann, message(c.id, Some(q.id), "two", 4))
        .await
        .unwrap();
    let later = r
        .chat
        .append_message(ann, message(c.id, Some(a.id), "three", 5))
        .await
        .unwrap();

    let artifact = |version: u32| ArtifactRow {
        id: Uuid::now_v7(),
        conversation_id: c.id,
        message_id: a.id,
        artifact_key: "retry.ts".to_owned(),
        version,
        kind: ArtifactKind::Code,
        title: "retry.ts".to_owned(),
        language: "typescript".to_owned(),
        content: format!("// v{version}"),
        created_at: at(4),
    };
    r.chat.add_artifact(ann, artifact(1)).await.unwrap();
    assert_eq!(
        r.chat.add_artifact(ann, artifact(3)).await,
        Err(RepoError::Conflict("version"))
    );
    r.chat.add_artifact(ann, artifact(2)).await.unwrap();
    assert_eq!(
        r.chat.add_artifact(bob, artifact(3)).await,
        Err(RepoError::NotFound)
    );
    let versions: Vec<u32> = r
        .chat
        .artifacts(owner, c.id)
        .await
        .unwrap()
        .iter()
        .map(|x| x.version)
        .collect();
    assert_eq!(versions, vec![1, 2]);

    let share = ShareLinkRow {
        id: Uuid::now_v7(),
        conversation_id: c.id,
        created_by: ann,
        visibility: ShareVisibility::Public,
        org_id: None,
        token_hash: "cd".repeat(32),
        upto_message_id: a.id,
        show_name: true,
        created_at: at(5),
        expires_at: None,
        revoked_at: None,
    };
    let share = r.chat.create_share(share).await.unwrap();
    assert!(share.show_name);
    let mut again = share.clone();
    again.id = Uuid::now_v7();
    assert_eq!(
        r.chat.create_share(again).await,
        Err(RepoError::Conflict("token_hash"))
    );
    let (link, chat_row, shown) = r.chat.shared(&share.token_hash, at(6)).await.unwrap();
    assert_eq!((link.id, chat_row.id), (share.id, c.id));
    assert_eq!(
        shown.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![q.id, a.id],
        "later messages are never shown"
    );
    assert!(!shown.iter().any(|m| m.id == later.id));
    assert_eq!(r.chat.shares(ann, c.id).await.unwrap(), vec![share.clone()]);
    assert_eq!(
        r.chat.revoke_share(bob, share.id, at(7)).await,
        Err(RepoError::NotFound)
    );
    r.chat.revoke_share(ann, share.id, at(7)).await.unwrap();
    assert!(matches!(
        r.chat.shared(&share.token_hash, at(8)).await,
        Err(RepoError::NotFound)
    ));

    // Deleting the project keeps its chats, outside any project.
    r.chat.delete_project(ann, project.id).await.unwrap();
    let kept = r.chat.conversation(owner, c.id).await.unwrap();
    assert_eq!(kept.project_id, None);

    // Memory and settings.
    let item = |user_id: Uuid, text: &str| MemoryItemRow {
        id: Uuid::now_v7(),
        user_id,
        content: text.to_owned(),
        source: MemorySource::User,
        conversation_id: Some(c.id),
        created_at: T0,
        updated_at: T0,
    };
    let one = r.chat.add_memory(item(ann, "likes tea")).await.unwrap();
    r.chat.add_memory(item(ann, "writes Rust")).await.unwrap();
    r.chat.add_memory(item(bob, "other")).await.unwrap();
    assert_eq!(r.chat.memory(ann).await.unwrap().len(), 2);
    assert_eq!(
        r.chat.delete_memory(bob, one.id).await,
        Err(RepoError::NotFound)
    );
    r.chat.delete_memory(ann, one.id).await.unwrap();
    assert_eq!(r.chat.clear_memory(ann).await.unwrap(), 1);
    assert_eq!(r.chat.memory(bob).await.unwrap().len(), 1);

    let defaults = r.chat.settings(ann, T0).await.unwrap();
    assert_eq!(defaults.custom_instructions, "");
    assert!(!defaults.memory_enabled);
    assert_eq!(defaults.settings, Value::Object(serde_json::Map::new()));
    let row = ChatSettingsRow {
        user_id: ann,
        custom_instructions: "Plain words.".to_owned(),
        memory_enabled: true,
        settings: json!({"default_model": "m"}),
        updated_at: at(1),
    };
    assert_eq!(r.chat.put_settings(row.clone()).await.unwrap(), row);
    let changed = ChatSettingsRow {
        memory_enabled: false,
        ..row
    };
    r.chat.put_settings(changed.clone()).await.unwrap();
    assert_eq!(r.chat.settings(ann, at(2)).await.unwrap(), changed);
}
