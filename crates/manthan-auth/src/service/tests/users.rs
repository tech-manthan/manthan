use manthan_protocol::manthan::admin::{AdminUser, UpdateUserRequest};
use pretty_assertions::assert_eq;

use super::*;
use crate::require_admin;

impl World {
    async fn update(
        &self,
        caller: &Caller,
        id: UserId,
        body: Value,
    ) -> Result<AdminUser, AuthError> {
        let body: UpdateUserRequest = request(body);
        self.svc.update_user(caller, id, body, meta()).await
    }
}

/// T-SIGN-05
#[tokio::test]
async fn unverified_admin_rejected_on_admin_routes() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Admin).await;
        let who = w.session("a@x.test").await;
        require_admin(&who, &*w.flags).unwrap();
        let unverify = json!({"email_verified": false});
        w.update(&Caller::Cli, id, unverify).await.unwrap();
        let who = w.session("a@x.test").await;
        let refused = require_admin(&who, &*w.flags);
        assert_eq!(code(refused), ErrorCode::EmailNotVerified);
        let caller = Caller::User(who);
        let body = request(json!({"email": "b@x.test", "role": "member"}));
        let refused = w.svc.create_user(&caller, body, meta()).await;
        assert_eq!(code(refused), ErrorCode::EmailNotVerified);
        // The flag for members does not change that.
        w.flags
            .set("auth.email_verification.required", json!(false));
        let refused = w.svc.delete_user(&caller, id, meta()).await;
        assert_eq!(code(refused), ErrorCode::EmailNotVerified);
    }
}

#[tokio::test]
async fn members_and_keys_are_not_admins() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let member = Caller::User(w.session("a@x.test").await);
        let refused = w.update(&member, id, json!({"role": "admin"})).await;
        assert_eq!(code(refused), ErrorCode::AdminRequired);
        w.user("root@x.test", Role::Admin).await;
        let key = w.api_key(&w.session("root@x.test").await).await;
        let by_key = Caller::User(w.bearer(&key).await.unwrap());
        let refused = w.update(&by_key, id, json!({"role": "admin"})).await;
        assert_eq!(code(refused), ErrorCode::ApiKeyNotAllowed);
    }
}

#[tokio::test]
async fn the_last_admin_and_oneself_are_protected() {
    for w in worlds().await {
        let root = w.user("root@x.test", Role::Admin).await;
        for body in [json!({"role": "member"}), json!({"status": "disabled"})] {
            let refused = w.update(&Caller::Cli, root, body).await;
            assert_eq!(code(refused), ErrorCode::InvalidStateChange);
        }
        let refused = w.svc.delete_user(&Caller::Cli, root, meta()).await;
        assert_eq!(code(refused), ErrorCode::InvalidStateChange);

        let other = w.user("b@x.test", Role::Admin).await;
        let caller = Caller::User(w.session("root@x.test").await);
        let own = w.update(&caller, root, json!({"role": "member"})).await;
        assert_eq!(code(own), ErrorCode::InvalidStateChange);
        // Harmless changes to oneself are fine.
        let named = w.update(&caller, root, json!({"display_name": "Root"}));
        assert_eq!(named.await.unwrap().user.display_name, "Root");
        w.svc.delete_user(&caller, other, meta()).await.unwrap();
        let again = w.svc.delete_user(&caller, other, meta()).await;
        assert_eq!(code(again), ErrorCode::NotFound);
    }
}

/// Two admins who demote each other at the same time.
#[tokio::test(flavor = "multi_thread")]
async fn one_admin_survives_a_race() {
    for w in worlds().await {
        let a = w.user("a@x.test", Role::Admin).await;
        let b = w.user("b@x.test", Role::Admin).await;
        let by_a = Caller::User(w.session("a@x.test").await);
        let by_b = Caller::User(w.session("b@x.test").await);
        let demote = || json!({"role": "member"});
        let (first, second) =
            tokio::join!(w.update(&by_a, b, demote()), w.update(&by_b, a, demote()));
        assert_ne!(first.is_ok(), second.is_ok());
        let admins = w.repos.users.count_active_admins().await.unwrap();
        assert_eq!(admins, 1);
    }
}

#[tokio::test]
async fn updates_are_audited_without_personal_data() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let body = json!({"plan": "free", "display_name": "Asha"});
        w.update(&Caller::Cli, id, body.clone()).await.unwrap();
        // The same again changes nothing.
        w.update(&Caller::Cli, id, body).await.unwrap();
        let details = json!({"plan": {"old": "member", "new": "free"},
            "display_name": "changed"});
        assert_eq!(w.audited("user.update"), [details]);
        let unknown = w.update(&Caller::Cli, id, json!({"plan": "nothing"}));
        assert_eq!(unknown.await.unwrap_err().param, Some("plan"));
    }
}

#[tokio::test]
async fn operators_can_send_a_reset_link() {
    for w in worlds().await {
        let body = json!({"email": "a@x.test", "role": "member", "send_reset_link": true});
        let created = w.svc.create_user(&Caller::Cli, request(body), meta());
        let id = created.await.unwrap().user.id;
        // No password yet.
        let login = w.try_login("a@x.test", PASSWORD, IP).await;
        assert_eq!(code(login), ErrorCode::InvalidCredentials);
        let sent = w.svc.send_password_reset(&Caller::Cli, id, meta());
        sent.await.unwrap();
        assert_eq!(w.mails(EmailKind::PasswordReset).await.len(), 2);
        let body = json!({"email": "A@x.test", "role": "member"});
        let taken = w.svc.create_user(&Caller::Cli, request(body), meta());
        assert_eq!(code(taken.await), ErrorCode::EmailTaken);
    }
}
