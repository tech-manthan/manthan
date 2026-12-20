use manthan_protocol::manthan::SignupSource;
use manthan_protocol::manthan::auth::WaitlistRequest;
use pretty_assertions::assert_eq;

use super::*;

impl World {
    async fn join(&self, email: &str) -> Result<(), AuthError> {
        let body: WaitlistRequest = request(json!({"email": email}));
        self.svc.join_waitlist(body, meta()).await
    }

    async fn waiting(&self) -> usize {
        self.svc.drain().await;
        let page = manthan_db::PageReq {
            limit: 100,
            after: None,
        };
        self.repos
            .waitlist
            .list(None, page)
            .await
            .unwrap()
            .items
            .len()
    }
}

fn created(outcome: Result<SignupOutcome, AuthError>) -> IssuedTokens {
    match outcome.unwrap() {
        SignupOutcome::Created(tokens) => tokens,
        SignupOutcome::Waitlisted => panic!("waitlisted"),
    }
}

/// T-AUTH-05
#[tokio::test]
async fn auth_waitlist_always_202_for_existing_account() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.join("a@x.test").await.unwrap();
        assert_eq!(w.waiting().await, 0);
        w.join("new@x.test").await.unwrap();
        assert_eq!(w.waiting().await, 1);
        w.join("NEW@x.test").await.unwrap();
        assert_eq!(w.waiting().await, 1);
        assert_eq!(w.audited("waitlist.join").len(), 1);
    }
}

/// T-AUTH-05
#[tokio::test]
async fn signup_email_taken_counts_against_per_ip_limit() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.flags.set("auth.signup.mode", json!("open"));
        for _ in 0..5 {
            let taken = w.signup(json!({"email": "A@x.test"})).await;
            assert_eq!(code(taken), ErrorCode::EmailTaken);
        }
        let blocked = w.signup(json!({"email": "a@x.test"})).await;
        assert_eq!(code(blocked), ErrorCode::TooManyAttempts);
    }
}

/// T-SIGN-01
#[tokio::test]
async fn signup_mode_invite_only_rejects_without_invite() {
    for w in worlds().await {
        let refused = w.signup(json!({"email": "a@x.test"})).await;
        assert_eq!(code(refused), ErrorCode::SignupClosed);
        let invite = w.invite(json!({})).await;
        let body = json!({"email": "a@x.test", "invite_code": invite.code});
        let tokens = created(w.signup(body).await);
        assert_eq!(tokens.user.plan.name, "member");
        assert_eq!(w.who(&tokens).await.user.email, "a@x.test");
    }
}

/// T-SIGN-01
#[tokio::test]
async fn signup_mode_closed_rejects_valid_invite() {
    for w in worlds().await {
        let invite = w.invite(json!({})).await;
        w.flags.set("auth.signup.mode", json!("closed"));
        let body = json!({"email": "a@x.test", "invite_code": invite.code});
        let refused = w.signup(body).await;
        assert_eq!(code(refused), ErrorCode::SignupClosed);
    }
}

/// T-SIGN-01
#[tokio::test]
async fn signup_per_ip_limit_returns_429() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("approval"));
        for i in 0..5 {
            let email = format!("u{i}@x.test");
            if i % 2 == 0 {
                let outcome = w.signup(json!({"email": email})).await.unwrap();
                assert!(matches!(outcome, SignupOutcome::Waitlisted));
            } else {
                w.join(&email).await.unwrap();
            }
        }
        let body = json!({"email": "u5@x.test"});
        let blocked = w.signup(body.clone()).await.unwrap_err();
        assert_eq!(blocked.code, ErrorCode::TooManyAttempts);
        assert!(blocked.retry_after.is_some());
        assert_eq!(code(w.join("u5@x.test").await), ErrorCode::TooManyAttempts);
        w.signup_from(body, "192.0.2.2").await.unwrap();
        assert_eq!(w.waiting().await, 6);
    }
}

/// T-SIGN-01
#[tokio::test]
async fn signup_domain_deny_list_enforced() {
    for w in worlds().await {
        let deny = json!(["mailinator.test"]);
        w.flags.set("auth.signup.email_domains_deny", deny);
        let invite = w.invite(json!({})).await;
        for code_field in [Value::Null, json!(invite.code)] {
            let body = json!({"email": "a@Mailinator.test", "invite_code": code_field});
            let refused = w.signup(body).await;
            assert_eq!(code(refused), ErrorCode::EmailDomainNotAllowed);
        }
        w.flags
            .set("auth.signup.email_domains_allow", json!(["x.test"]));
        let body = json!({"email": "a@y.test", "invite_code": invite.code});
        let refused = w.signup(body).await;
        assert_eq!(code(refused), ErrorCode::EmailDomainNotAllowed);
    }
}

/// T-SIGN-01
#[tokio::test]
async fn signup_captcha_required_when_enabled() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        w.flags.set("auth.signup.captcha", json!("turnstile"));
        for token in [Value::Null, json!(""), json!("bad")] {
            let body = json!({"email": "a@x.test", "captcha_token": token});
            let refused = w.signup(body).await;
            assert_eq!(code(refused), ErrorCode::CaptchaFailed);
        }
        let body = json!({"email": "a@x.test", "captcha_token": "solved"});
        w.signup(body).await.unwrap();
    }
}

/// T-SIGN-02
#[tokio::test]
async fn invite_invalid_same_code_for_unknown_and_revoked() {
    for w in worlds().await {
        w.flags.set("auth.signup.per_ip_limit", json!(0));
        let invite = w.invite(json!({})).await;
        let revoked = w
            .svc
            .revoke_invite(&Caller::Cli, None, invite.invite.id, meta());
        revoked.await.unwrap();
        let expired = w.invite(json!({"expires_in": "1h"})).await;
        w.after(Duration::from_hours(1));
        let mut messages = Vec::new();
        for invite_code in ["mki_unknown", &invite.code, &expired.code] {
            let body = json!({"email": "a@x.test", "invite_code": invite_code});
            let error = w.signup(body).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::InviteInvalid);
            messages.push(error.message.unwrap());
        }
        let generic = "This invite link is not valid.";
        let reasons = ["This invite was revoked.", "This invite has expired."];
        assert_eq!(messages, [generic, reasons[0], reasons[1]]);
    }
}

/// T-SIGN-03: the last use of an invite goes to one sign-up.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_signups_use_an_invite_once() {
    for w in worlds().await {
        w.flags.set("auth.signup.per_ip_limit", json!(0));
        let invite = w.invite(json!({"max_uses": 2})).await;
        let signups = (0..8).map(|i| {
            let email = format!("u{i}@x.test");
            w.signup(json!({"email": email, "invite_code": invite.code}))
        });
        let done = join_all(signups).await;
        let errors: Vec<_> = done.into_iter().filter_map(Result::err).collect();
        assert_eq!(errors.len(), 6);
        assert!(errors.iter().all(|e| e.code == ErrorCode::InviteInvalid));
        assert_eq!(w.audited("user.signup").len(), 2);
    }
}

/// T-SIGN-04
#[tokio::test]
async fn signup_ignores_role_and_plan_fields() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        let body = json!({"email": "a@x.test", "role": "admin", "plan": "admin"});
        let tokens = created(w.signup(body).await);
        assert_eq!(tokens.user.role, Role::Member);
        assert_eq!(tokens.user.plan.name, "free");
    }
}

/// T-SIGN-05
#[tokio::test]
async fn admin_created_is_audited_and_mailed() {
    for w in worlds().await {
        w.user("root@x.test", Role::Admin).await;
        w.user("member@x.test", Role::Member).await;
        let before = w.audited("user.admin_created").len();
        let body = json!({"role": "admin", "email": "new@x.test"});
        let invite = w.invite(body).await;
        let body = json!({"email": "new@x.test", "invite_code": invite.code});
        let tokens = created(w.signup(body).await);
        assert_eq!(tokens.user.role, Role::Admin);
        assert_eq!(w.audited("user.admin_created").len(), before + 1);
        let mails = w.mails(EmailKind::AdminCreated).await;
        assert_eq!(mails.last().unwrap().to, "root@x.test");
        assert!(mails.last().unwrap().text_body.contains("new@x.test"));
        assert!(mails.iter().all(|m| m.to == "root@x.test"));
    }
}

/// T-SIGN-05
#[tokio::test]
async fn invite_email_lock_mismatch_rejected() {
    for w in worlds().await {
        let invite = w.invite(json!({"email": "a@x.test"})).await;
        let body = json!({"email": "b@x.test", "invite_code": invite.code});
        let refused = w.signup(body).await;
        assert_eq!(code(refused), ErrorCode::InviteInvalid);
    }
}

/// T-SIGN-05
#[tokio::test]
async fn invite_locked_signup_starts_unverified() {
    for w in worlds().await {
        let invite = w.invite(json!({"email": "A@x.test"})).await;
        assert_eq!(w.mails(EmailKind::Invite).await.len(), 1);
        let body = json!({"email": "a@x.test", "invite_code": invite.code});
        let tokens = created(w.signup(body).await);
        assert!(!tokens.user.email_verified);
        assert_eq!(w.mails(EmailKind::VerifyEmail).await.len(), 1);
    }
}

/// T-EGR-01
#[tokio::test]
async fn display_name_control_chars_rejected() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        for name in ["Asha\r\nBcc: x@y", "Asha\u{202E}", &"x".repeat(101)] {
            let body = json!({"email": "a@x.test", "display_name": name});
            let error = w.signup(body).await.unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidBody);
            assert_eq!(error.param, Some("display_name"));
        }
    }
}

#[tokio::test]
async fn waitlist_can_be_off() {
    for w in worlds().await {
        w.flags.set("auth.waitlist.enabled", json!(false));
        assert_eq!(code(w.join("a@x.test").await), ErrorCode::FeatureDisabled);
    }
}

#[tokio::test]
async fn approved_people_sign_up_with_the_mailed_link() {
    for w in worlds().await {
        w.join("first@x.test").await.unwrap();
        w.join("a@x.test").await.unwrap();
        w.join("last@x.test").await.unwrap();
        assert_eq!(w.waiting().await, 3);
        let page = manthan_db::PageReq {
            limit: 100,
            after: None,
        };
        let rows = w.repos.waitlist.list(None, page).await.unwrap().items;
        let row = rows.iter().find(|r| r.email == "a@x.test").unwrap();
        let id = manthan_protocol::ids::WaitlistId::from_uuid(row.id);
        let decide = || request(json!({}));
        let approved = w.svc.approve_waitlist(&Caller::Cli, id, decide(), meta());
        let entry = approved.await.unwrap();
        assert_eq!(entry.email, "a@x.test");
        assert!(entry.invite_id.is_some());
        let again = w.svc.deny_waitlist(&Caller::Cli, id, decide(), meta());
        assert_eq!(code(again.await), ErrorCode::AlreadyDecided);

        let mails = w.mails(EmailKind::WaitlistApproved).await;
        let body = json!({"email": "a@x.test", "invite_code": secret_of(&mails[0])});
        let tokens = created(w.signup(body).await);
        assert_eq!(tokens.user.plan.name, "free");
        let user = w.repos.users.get(tokens.user.id.uuid()).await.unwrap();
        assert_eq!(user.signup_source, SignupSource::Waitlist);

        let unknown = manthan_protocol::ids::WaitlistId::new_v7();
        let missing = w.svc.deny_waitlist(&Caller::Cli, unknown, decide(), meta());
        assert_eq!(code(missing.await), ErrorCode::NotFound);
    }
}
