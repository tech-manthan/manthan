use manthan_protocol::manthan::UserStatus;
use manthan_protocol::manthan::auth::{ChangePasswordRequest, ResetPasswordRequest};
use pretty_assertions::assert_eq;

use super::*;

impl World {
    async fn forgot(&self, email: &str) -> Result<(), AuthError> {
        self.svc.forgot_password(email, meta()).await
    }

    /// Asks for a reset link and returns its token.
    async fn reset_token(&self, email: &str) -> String {
        self.forgot(email).await.unwrap();
        secret_of(self.mails(EmailKind::PasswordReset).await.last().unwrap())
    }

    async fn reset(&self, token: &str, password: &str) -> Result<(), AuthError> {
        let body: ResetPasswordRequest = request(json!({"token": token, "new_password": password}));
        self.svc.reset_password(body, meta()).await
    }
}

/// T-AUTH-05
#[tokio::test]
async fn auth_password_forgot_always_202_same_body() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let disabled = w.user("off@x.test", Role::Member).await;
        let disable = request(json!({"status": UserStatus::Disabled}));
        let updated = w.svc.update_user(&Caller::Cli, disabled, disable, meta());
        updated.await.unwrap();
        for email in ["a@x.test", "nobody@x.test", "off@x.test", "not an email"] {
            w.forgot(email).await.unwrap();
        }
        let mails = w.mails(EmailKind::PasswordReset).await;
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].to, "a@x.test");
    }
}

/// T-AUTH-05
#[tokio::test]
async fn auth_password_forgot_does_not_wait_for_mailer() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.mailer.slow.store(true, Ordering::SeqCst);
        let start = std::time::Instant::now();
        w.forgot("a@x.test").await.unwrap();
        assert!(start.elapsed() < Duration::from_millis(500));
        // It is sent all the same.
        assert_eq!(w.mails(EmailKind::PasswordReset).await.len(), 1);
    }
}

#[tokio::test]
async fn forgot_password_is_rate_limited() {
    for w in worlds().await {
        for _ in 0..5 {
            w.forgot("nobody@x.test").await.unwrap();
        }
        let blocked = w.forgot("nobody@x.test").await;
        assert_eq!(code(blocked), ErrorCode::TooManyAttempts);
    }
}

/// T-AUTH-06
#[tokio::test]
async fn auth_reset_token_single_use() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let token = w.reset_token("a@x.test").await;
        w.reset(&token, NEW_PASSWORD).await.unwrap();
        let again = w.reset(&token, NEW_PASSWORD).await;
        assert_eq!(code(again), ErrorCode::InvalidToken);
        let old = w.try_login("a@x.test", PASSWORD, IP).await;
        assert_eq!(code(old), ErrorCode::InvalidCredentials);
        w.try_login("a@x.test", NEW_PASSWORD, IP).await.unwrap();
    }
}

/// T-AUTH-06: of two resets at the same time, one wins.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_resets_use_a_token_once() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let token = w.reset_token("a@x.test").await;
        let resets = (0..8).map(|_| w.reset(&token, NEW_PASSWORD));
        let done = join_all(resets).await;
        assert_eq!(done.iter().filter(|r| r.is_ok()).count(), 1);
    }
}

/// T-AUTH-06
#[tokio::test]
async fn auth_reset_token_expires_after_ttl() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let token = w.reset_token("a@x.test").await;
        w.after(Duration::from_mins(61));
        let late = w.reset(&token, NEW_PASSWORD).await;
        assert_eq!(code(late), ErrorCode::InvalidToken);
    }
}

/// T-AUTH-06
#[tokio::test]
async fn auth_new_reset_token_invalidates_older() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let first = w.reset_token("a@x.test").await;
        let second = w.reset_token("a@x.test").await;
        let old = w.reset(&first, NEW_PASSWORD).await;
        assert_eq!(code(old), ErrorCode::InvalidToken);
        w.reset(&second, NEW_PASSWORD).await.unwrap();
    }
}

/// T-AUTH-06
#[tokio::test]
async fn auth_verify_token_cannot_reset_password() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        w.signup(json!({"email": "a@x.test"})).await.unwrap();
        let mails = w.mails(EmailKind::VerifyEmail).await;
        let token = secret_of(&mails[0]);
        let reset = w.reset(&token, NEW_PASSWORD).await;
        assert_eq!(code(reset), ErrorCode::InvalidToken);
        // Nor the other way round, and the refused use did not spend it.
        let reset = Secret::new(w.reset_token("a@x.test").await);
        let verify = w.svc.verify_email(reset, meta()).await;
        assert_eq!(code(verify), ErrorCode::InvalidToken);
        let verify = w.svc.verify_email(Secret::new(token), meta());
        verify.await.unwrap();
        assert!(w.session("a@x.test").await.user.email_verified);
    }
}

#[tokio::test]
async fn verification_can_be_resent_once_a_minute() {
    for w in worlds().await {
        w.flags
            .set("auth.signup.hide_existing_accounts", json!(false));
        w.flags.set("auth.signup.mode", json!("open"));
        w.signup(json!({"email": "a@x.test"})).await.unwrap();
        let who = w.session("a@x.test").await;
        w.svc.resend_verification(&who, meta()).await.unwrap();
        let again = w.svc.resend_verification(&who, meta()).await;
        assert_eq!(code(again), ErrorCode::TooManyAttempts);
        assert_eq!(w.mails(EmailKind::VerifyEmail).await.len(), 2);
    }
}

/// T-AUTH-08
#[tokio::test]
async fn breached_password_rejected() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.flags.set("auth.signup.mode", json!("open"));
        let body = json!({"email": "b@x.test", "password": "password123"});
        let signup = w.signup(body.clone()).await;
        assert_eq!(code(signup), ErrorCode::PasswordPolicy);
        let token = w.reset_token("a@x.test").await;
        let reset = w.reset(&token, "password123").await;
        assert_eq!(code(reset), ErrorCode::PasswordPolicy);
        // The refused password did not spend the link.
        w.reset(&token, NEW_PASSWORD).await.unwrap();
        // Only in the large bundled list (xato.net via SecLists), not in the handwritten one.
        let listed = json!({"email": "c@x.test", "password": "ybrbnbyf"});
        assert_eq!(
            code(w.signup(listed.clone()).await),
            ErrorCode::PasswordPolicy
        );
        w.flags.set("auth.password.breached_check", json!(false));
        w.signup(body).await.unwrap();
        w.signup(listed).await.unwrap();
    }
}

/// T-SESS-06
#[tokio::test]
async fn password_reset_revokes_api_keys() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let tokens = w.login("a@x.test").await;
        let key = w.api_key(&w.who(&tokens).await).await;
        w.bearer(&key).await.unwrap();
        let token = w.reset_token("a@x.test").await;
        w.reset(&token, NEW_PASSWORD).await.unwrap();
        assert_eq!(code(w.bearer(&key).await), ErrorCode::InvalidApiKey);
        let access = w.bearer(tokens.access_token.expose()).await;
        assert_eq!(code(access), ErrorCode::InvalidAccessToken);
        let refresh = w.refresh(&tokens).await;
        assert_eq!(code(refresh), ErrorCode::InvalidRefreshToken);
    }
}

/// T-SESS-06
#[tokio::test]
async fn password_change_revokes_api_keys_by_default() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let other = w.login("a@x.test").await;
        let tokens = w.login("a@x.test").await;
        let who = w.who(&tokens).await;
        let key = w.api_key(&who).await;
        let change = |current: &str, new: &str, extra: Value| {
            let mut body = json!({"current_password": current, "new_password": new});
            let extra = extra.as_object().unwrap().clone();
            body.as_object_mut().unwrap().extend(extra);
            request::<ChangePasswordRequest>(body)
        };
        let keep = change(PASSWORD, NEW_PASSWORD, json!({"revoke_api_keys": false}));
        w.svc.change_password(&who, keep, meta()).await.unwrap();
        w.bearer(&key).await.unwrap();
        // This session stays, the others end.
        w.bearer(tokens.access_token.expose()).await.unwrap();
        let ended = w.bearer(other.access_token.expose()).await;
        assert_eq!(code(ended), ErrorCode::InvalidAccessToken);

        let wrong = change(PASSWORD, NEW_PASSWORD, json!({}));
        let wrong = w.svc.change_password(&who, wrong, meta()).await;
        assert_eq!(code(wrong), ErrorCode::InvalidCredentials);
        let default = change(NEW_PASSWORD, PASSWORD, json!({}));
        w.svc.change_password(&who, default, meta()).await.unwrap();
        assert_eq!(code(w.bearer(&key).await), ErrorCode::InvalidApiKey);
        w.refresh(&tokens).await.unwrap();
    }
}
