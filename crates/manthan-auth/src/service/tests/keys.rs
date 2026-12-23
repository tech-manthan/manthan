use manthan_protocol::manthan::me::{CreateApiKeyRequest, CreatedApiKey};
use pretty_assertions::assert_eq;

use super::*;
use crate::service::DAY;

impl World {
    async fn try_key(&self, who: &Principal, body: Value) -> Result<CreatedApiKey, AuthError> {
        let owner = UserId::from_uuid(who.user.id);
        let body: CreateApiKeyRequest = request(body);
        let caller = Caller::User(who.clone());
        self.svc.create_api_key(&caller, owner, body, meta()).await
    }

    /// Creates a key with the defaults.
    pub async fn api_key(&self, who: &Principal) -> String {
        self.try_key(who, json!({"name": "test"}))
            .await
            .unwrap()
            .key
    }

    async fn try_invite(&self, who: &Principal, body: Value) -> Result<CreatedInvite, AuthError> {
        let caller = Caller::User(who.clone());
        self.svc.create_invite(&caller, request(body), meta()).await
    }
}

/// T-SESS-06
#[tokio::test]
async fn api_key_create_requires_recent_auth() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let tokens = w.login("a@x.test").await;
        w.api_key(&w.who(&tokens).await).await;
        w.after(Duration::from_mins(6));
        let refreshed = w.refresh(&tokens).await.unwrap();
        for tokens in [&tokens, &refreshed] {
            let who = w.who(tokens).await;
            let refused = w.try_key(&who, json!({"name": "test"})).await;
            assert_eq!(code(refused), ErrorCode::ReauthenticationRequired);
        }
        let who = w.who(&refreshed).await;
        let body = |password| json!({"name": "test", "current_password": password});
        let wrong = w.try_key(&who, body("wrong")).await;
        assert_eq!(code(wrong), ErrorCode::InvalidCredentials);
        w.try_key(&who, body(PASSWORD)).await.unwrap();
    }
}

/// T-SESS-06
#[tokio::test]
async fn api_key_create_sends_email() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let key = w.api_key(&w.session("a@x.test").await).await;
        let mails = w.mails(EmailKind::ApiKeyCreated).await;
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].to, "a@x.test");
        assert!(!mails[0].text_body.contains(&key));
        assert!(!format!("{:?}", w.audit.events()).contains(&key));
    }
}

/// T-KEY-01
#[tokio::test]
async fn api_key_stored_only_as_sha256() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let key = w.api_key(&w.session("a@x.test").await).await;
        let secret = key.strip_prefix("mk_live_").unwrap();
        let row = w
            .repos
            .api_keys
            .find_by_prefix(&secret[..12])
            .await
            .unwrap();
        assert_eq!(row.prefix, secret[..12]);
        assert_eq!(row.key_hash, crate::secrets::sha256_hex(&key));
        let dump = format!("{row:?}");
        assert!(!dump.contains(secret) && !dump.contains(&secret[12..]));
    }
}

/// T-KEY-01
#[tokio::test]
async fn api_key_expired_rejected() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let body = json!({"name": "test", "expires_in_days": 1});
        let key = w.try_key(&who, body).await.unwrap().key;
        w.bearer(&key).await.unwrap();
        w.after(DAY);
        assert_eq!(code(w.bearer(&key).await), ErrorCode::InvalidApiKey);
    }
}

#[tokio::test]
async fn api_key_rules() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        for (body, param) in [
            (json!({"name": " "}), "name"),
            (json!({"name": "k", "scopes": []}), "scopes"),
            (
                json!({"name": "k", "expires_in_days": 0}),
                "expires_in_days",
            ),
            (
                json!({"name": "k", "expires_in_days": 366}),
                "expires_in_days",
            ),
        ] {
            let error = w.try_key(&who, body).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidBody);
            assert_eq!(error.param, Some(param));
        }
        let created = w.try_key(&who, json!({"name": "k"})).await.unwrap();
        let ninety_days = w.now().saturating_add(DAY * 90);
        assert_eq!(created.api_key.expires_at, Some(ninety_days.as_secs()));
        // Nobody makes a key for somebody else.
        let other = w.user("b@x.test", Role::Admin).await;
        let caller = Caller::User(who);
        let body = request(json!({"name": "k"}));
        let refused = w.svc.create_api_key(&caller, other, body, meta()).await;
        assert_eq!(code(refused), ErrorCode::NotFound);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn api_key_limit_holds_under_parallel_requests() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        w.flags.set("auth.api_keys.max_per_user", json!(3));
        let keys = join_all((0..8).map(|_| w.try_key(&who, json!({"name": "k"})))).await;
        let refused: Vec<_> = keys.into_iter().filter_map(Result::err).collect();
        assert_eq!(refused.len(), 5);
        let limit = ErrorCode::ApiKeyLimitReached;
        assert!(refused.iter().all(|e| e.code == limit));
    }
}

#[tokio::test]
async fn revoked_keys_stop_at_once_and_keys_cannot_manage_keys() {
    for w in worlds().await {
        let owner = w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let created = w.try_key(&who, json!({"name": "k"})).await.unwrap();
        let by_key = w.bearer(&created.key).await.unwrap();
        let refused = w.try_key(&by_key, json!({"name": "k"})).await;
        assert_eq!(code(refused), ErrorCode::ApiKeyNotAllowed);

        w.user("b@x.test", Role::Member).await;
        let stranger = Caller::User(w.session("b@x.test").await);
        let id = created.api_key.id;
        let theirs = w.svc.revoke_api_key(&stranger, Some(owner), id, meta());
        assert_eq!(code(theirs.await), ErrorCode::AdminRequired);
        let caller = Caller::User(who);
        let revoked = w.svc.revoke_api_key(&caller, Some(owner), id, meta());
        revoked.await.unwrap();
        let gone = w.bearer(&created.key).await;
        assert_eq!(code(gone), ErrorCode::InvalidApiKey);
        let junk = w.bearer("mk_live_nothing").await;
        assert_eq!(code(junk), ErrorCode::InvalidApiKey);
    }
}

/// T-SIGN-04
#[tokio::test]
async fn member_invite_always_grants_member_role() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.flags.set("auth.invites.who_can_invite", json!("members"));
        let who = w.session("a@x.test").await;
        let body = json!({"role": "admin", "plan": "admin", "email": "b@x.test"});
        let created = w.try_invite(&who, body).await.unwrap();
        assert_eq!(created.invite.role, Role::Member);
        assert_eq!(created.invite.plan, "member");
        assert!(created.url.ends_with(&created.code));
        // Members cannot make the server write to strangers.
        assert_eq!(w.mails(EmailKind::Invite).await.len(), 0);
        w.flags.set("auth.invites.max_per_user", json!(1));
        let full = w.try_invite(&who, json!({})).await;
        assert_eq!(code(full), ErrorCode::InviteLimitReached);
    }
}

/// Request 45: a member invite admits at most `auth.invites.member_max_uses` people.
#[tokio::test]
async fn member_invite_max_uses_is_capped_by_a_flag() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.user("root@x.test", Role::Admin).await;
        w.flags.set("auth.invites.who_can_invite", json!("members"));
        let who = w.session("a@x.test").await;
        let error = w
            .try_invite(&who, json!({"max_uses": 2}))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidBody);
        assert_eq!(error.param, Some("max_uses"));
        w.flags.set("auth.invites.member_max_uses", json!(3));
        let created = w.try_invite(&who, json!({"max_uses": 3})).await.unwrap();
        assert_eq!(created.invite.max_uses, 3);
        let over = w
            .try_invite(&who, json!({"max_uses": 4}))
            .await
            .unwrap_err();
        assert_eq!(over.param, Some("max_uses"));
        // Admins are not limited.
        let admin = w.session("root@x.test").await;
        let created = w.try_invite(&admin, json!({"max_uses": 50})).await.unwrap();
        assert_eq!(created.invite.max_uses, 50);
    }
}

/// T-SIGN-04
#[tokio::test]
async fn member_invites_disabled_by_default() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let refused = w.try_invite(&who, json!({})).await;
        assert_eq!(code(refused), ErrorCode::InvitesDisabled);
    }
}

/// T-SIGN-05
#[tokio::test]
async fn admin_invite_requires_email_lock_and_single_use() {
    for w in worlds().await {
        let admin = w.user("a@x.test", Role::Admin).await;
        let who = w.session("a@x.test").await;
        for (body, param) in [
            (json!({"role": "admin"}), "email"),
            (
                json!({"role": "admin", "email": "b@x.test", "max_uses": 2}),
                "max_uses",
            ),
            (json!({"max_uses": 0}), "max_uses"),
            (json!({"plan": "nothing"}), "plan"),
            (json!({"expires_in": "31d"}), "expires_in"),
        ] {
            let error = w.try_invite(&who, body).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidBody);
            assert_eq!(error.param, Some(param));
        }
        let body = json!({"role": "admin", "email": "b@x.test"});
        let invite = w.try_invite(&who, body).await.unwrap();
        // An admin invite dies with the rights of the admin who made it.
        w.user("root@x.test", Role::Admin).await;
        let demote = request(json!({"role": "member"}));
        let demoted = w.svc.update_user(&Caller::Cli, admin, demote, meta());
        demoted.await.unwrap();
        let body = json!({"email": "b@x.test", "invite_code": invite.code});
        assert_eq!(code(w.signup(body).await), ErrorCode::InviteInvalid);
    }
}
