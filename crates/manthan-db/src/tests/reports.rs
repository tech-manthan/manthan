//! What every [`crate::ReportRepo`] must do, on the fake, SQLite and Postgres.

use pretty_assertions::assert_eq;
use serde_json::json;
use uuid::Uuid;

use super::suite::{FIRST, T0, at, new_audit, user};
use crate::chat::{
    ConversationRow, MessageRole, MessageRow, MessageStatus, ShareLinkRow, ShareVisibility,
};
use crate::reports::{
    AbuseReportRow, ReportAction, ReportDecision, ReportFilter, ReportReason, ReportStatus,
    ReportTarget,
};
use crate::rows::{Actor, AuditQuery, PageReq};
use crate::{RepoError, Repos};

fn report(reporter: Option<Uuid>, kind: ReportTarget, target: &str, ms: i64) -> AbuseReportRow {
    AbuseReportRow {
        id: Uuid::now_v7(),
        reporter_id: reporter,
        target_kind: kind,
        target_id: target.to_owned(),
        reason: ReportReason::Spam,
        details: "buy now".to_owned(),
        status: ReportStatus::Open,
        action: ReportAction::None,
        resolved_by: None,
        resolution_note: String::new(),
        created_at: at(ms),
        resolved_at: None,
    }
}

fn decision(by: Uuid, status: ReportStatus, action: ReportAction, ms: i64) -> ReportDecision {
    ReportDecision {
        status,
        action,
        by,
        note: "checked".to_owned(),
        now: at(ms),
        revoke_share: None,
        audit: new_audit(Actor::User(by), "report.resolve", at(ms)),
    }
}

/// A chat of `owner` with one message and a public share link of it.
async fn shared_chat(r: &Repos, owner: Uuid) -> (ConversationRow, MessageRow, ShareLinkRow) {
    let conv = ConversationRow {
        id: Uuid::now_v7(),
        user_id: owner,
        org_id: None,
        project_id: None,
        title: "Weekend plans".to_owned(),
        model: "m".to_owned(),
        instructions: String::new(),
        pinned: false,
        archived_at: None,
        current_leaf_id: None,
        created_at: T0,
        updated_at: T0,
    };
    let conv = r.chat.create_conversation(conv).await.unwrap();
    let message = MessageRow {
        id: Uuid::now_v7(),
        conversation_id: conv.id,
        parent_id: None,
        role: MessageRole::User,
        content: json!([
            {"type": "text", "text": "first"},
            {"type": "image_url", "image_url": {"url": "data:,"}},
            {"type": "text", "text": "second"}
        ]),
        model: None,
        status: MessageStatus::Complete,
        error_code: None,
        prompt_tokens: 0,
        completion_tokens: 0,
        finish_reason: None,
        created_at: T0,
    };
    let message = r.chat.append_message(owner, message).await.unwrap();
    let share = ShareLinkRow {
        id: Uuid::now_v7(),
        conversation_id: conv.id,
        created_by: owner,
        visibility: ShareVisibility::Public,
        org_id: None,
        token_hash: "ef".repeat(32),
        upto_message_id: message.id,
        show_name: false,
        created_at: T0,
        expires_at: None,
        revoked_at: None,
    };
    let share = r.chat.create_share(share).await.unwrap();
    (conv, message, share)
}

pub async fn reports_are_capped_per_reporter_and_listed_newest_first(r: Repos) {
    let ann = user(&r, "ann@example.test").await;
    let bob = user(&r, "bob@example.test").await;
    let first = report(Some(ann), ReportTarget::User, "usr_x", 10);
    let stored = r.reports.create(first.clone(), at(0), 2).await.unwrap();
    assert_eq!(stored, first);
    let second = report(Some(ann), ReportTarget::Message, "msg_x", 20);
    r.reports.create(second.clone(), at(0), 2).await.unwrap();
    // The third in the window is refused and stores nothing.
    let third = report(Some(ann), ReportTarget::User, "usr_y", 30);
    assert_eq!(
        r.reports.create(third.clone(), at(0), 2).await,
        Err(RepoError::Conflict("daily_limit"))
    );
    assert_eq!(r.reports.get(third.id).await, Err(RepoError::NotFound));
    // Reports from before the window do not count; others have their own count.
    r.reports.create(third.clone(), at(15), 2).await.unwrap();
    r.reports
        .create(report(Some(bob), ReportTarget::User, "usr_x", 40), at(0), 2)
        .await
        .unwrap();
    assert_eq!(r.reports.count_by_reporter(ann, at(0)).await.unwrap(), 3);
    assert_eq!(r.reports.count_by_reporter(ann, at(25)).await.unwrap(), 1);

    let all = r
        .reports
        .list(ReportFilter::default(), FIRST)
        .await
        .unwrap();
    assert_eq!(all.items.len(), 4);
    assert!(all.items.windows(2).all(|w| w[0].id > w[1].id));
    let users = ReportFilter {
        kind: Some(ReportTarget::User),
        ..ReportFilter::default()
    };
    let page = PageReq {
        limit: 1,
        after: None,
    };
    let one = r.reports.list(users, page).await.unwrap();
    assert!(one.has_more);
    let next = PageReq {
        limit: 5,
        after: Some(one.items[0].id),
    };
    let rest = r.reports.list(users, next).await.unwrap();
    assert_eq!(rest.items.len(), 2);
    assert!(
        rest.items
            .iter()
            .all(|x| x.target_kind == ReportTarget::User)
    );
    let resolved = ReportFilter {
        status: Some(ReportStatus::Resolved),
        ..ReportFilter::default()
    };
    assert_eq!(r.reports.list(resolved, FIRST).await.unwrap().items, []);
}

pub async fn deciding_a_report_is_once_with_its_audit_row_and_share_revocation(r: Repos) {
    let admin = user(&r, "admin@example.test").await;
    let ann = user(&r, "ann@example.test").await;
    let (_, _, share) = shared_chat(&r, ann).await;
    let target = format!("shr_{}", share.id.simple());
    let row = report(Some(ann), ReportTarget::ShareLink, &target, 1);
    r.reports.create(row.clone(), at(0), 10).await.unwrap();

    assert!(matches!(
        r.reports
            .decide(
                row.id,
                decision(admin, ReportStatus::Open, ReportAction::None, 2)
            )
            .await,
        Err(RepoError::Constraint(_))
    ));
    let mut d = decision(admin, ReportStatus::Resolved, ReportAction::RevokeShare, 3);
    d.revoke_share = Some(share.id);
    let decided = r.reports.decide(row.id, d).await.unwrap();
    assert_eq!(decided.status, ReportStatus::Resolved);
    assert_eq!(decided.action, ReportAction::RevokeShare);
    assert_eq!(decided.resolved_by, Some(admin));
    assert_eq!(decided.resolution_note, "checked");
    assert_eq!(decided.resolved_at, Some(at(3)));
    assert_eq!(r.reports.get(row.id).await.unwrap(), decided);
    // The link stopped working.
    assert_eq!(
        r.chat.shared(&share.token_hash, at(4)).await.map(drop),
        Err(RepoError::NotFound)
    );
    let audit = r
        .audit
        .list(
            AuditQuery {
                action_prefix: Some("report.".to_owned()),
                ..AuditQuery::default()
            },
            FIRST,
        )
        .await
        .unwrap();
    assert_eq!(audit.items.len(), 1);

    // Once only, and nothing of the second try is stored.
    assert_eq!(
        r.reports
            .decide(
                row.id,
                decision(admin, ReportStatus::Dismissed, ReportAction::None, 5)
            )
            .await,
        Err(RepoError::Conflict("already_decided"))
    );
    assert_eq!(
        r.reports
            .decide(
                Uuid::now_v7(),
                decision(admin, ReportStatus::Dismissed, ReportAction::None, 5)
            )
            .await,
        Err(RepoError::NotFound)
    );
    let audit = r.audit.list(AuditQuery::default(), FIRST).await.unwrap();
    assert_eq!(audit.items.len(), 1);

    // A link that is gone already is not an error.
    let other = report(Some(ann), ReportTarget::ShareLink, "shr_gone", 6);
    r.reports.create(other.clone(), at(0), 10).await.unwrap();
    let mut d = decision(admin, ReportStatus::Resolved, ReportAction::RevokeShare, 7);
    d.revoke_share = Some(Uuid::now_v7());
    r.reports.decide(other.id, d).await.unwrap();
}

pub async fn report_subjects_name_the_owner_and_an_excerpt(r: Repos) {
    let ann = user(&r, "ann@example.test").await;
    let (conv, message, share) = shared_chat(&r, ann).await;
    let of = |kind, id| {
        let r = r.clone();
        async move { r.reports.subject(kind, id).await }
    };
    let s = of(ReportTarget::Message, message.id).await.unwrap();
    assert_eq!(
        (s.owner_id, s.excerpt.as_str()),
        (Some(ann), "first\nsecond")
    );
    let s = of(ReportTarget::Conversation, conv.id).await.unwrap();
    assert_eq!(
        (s.owner_id, s.excerpt.as_str()),
        (Some(ann), "Weekend plans")
    );
    let s = of(ReportTarget::ShareLink, share.id).await.unwrap();
    assert_eq!(
        (s.owner_id, s.excerpt.as_str()),
        (Some(ann), "Weekend plans")
    );
    let s = of(ReportTarget::User, ann).await.unwrap();
    assert_eq!(s.owner_id, Some(ann));
    for kind in [
        ReportTarget::Message,
        ReportTarget::Conversation,
        ReportTarget::ShareLink,
        ReportTarget::User,
    ] {
        assert_eq!(of(kind, Uuid::now_v7()).await, Err(RepoError::NotFound));
    }
    r.users.soft_delete(ann, at(9)).await.unwrap();
    assert_eq!(of(ReportTarget::User, ann).await, Err(RepoError::NotFound));
}

pub async fn erasure_removes_the_reporter_and_their_words(r: Repos) {
    let ann = user(&r, "ann@example.test").await;
    let bob = user(&r, "bob@example.test").await;
    let theirs = report(Some(ann), ReportTarget::User, "usr_bob", 1);
    let other = report(Some(bob), ReportTarget::User, "usr_ann", 2);
    r.reports.create(theirs.clone(), at(0), 10).await.unwrap();
    r.reports.create(other.clone(), at(0), 10).await.unwrap();
    r.users.anonymise(ann, at(5)).await.unwrap();
    let kept = r.reports.get(theirs.id).await.unwrap();
    assert_eq!((kept.reporter_id, kept.details.as_str()), (None, ""));
    assert_eq!(kept.target_id, "usr_bob");
    assert_eq!(r.reports.get(other.id).await.unwrap(), other);
}
