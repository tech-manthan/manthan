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

    /// The behaviour before request 10: 201 with a session, 409 for a taken address.
    fn reveal_existing_accounts(&self) {
        self.flags
            .set("auth.signup.hide_existing_accounts", json!(false));
    }
}

fn created(outcome: Result<SignupOutcome, AuthError>) -> IssuedTokens {
    match outcome.unwrap() {
        SignupOutcome::Created(tokens) => tokens,
        other => panic!("not created: {other:?}"),
    }
}

fn check_email(outcome: Result<SignupOutcome, AuthError>) {
    match outcome.unwrap() {
        SignupOutcome::CheckEmail => {}
        other => panic!("not check_email: {other:?}"),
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
        w.reveal_existing_accounts();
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
        w.reveal_existing_accounts();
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
        w.reveal_existing_accounts();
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
        w.reveal_existing_accounts();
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
        w.reveal_existing_accounts();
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
        w.reveal_existing_accounts();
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

/// Request 10, T-AUTH-05: a taken address gets the answer a new one gets, after the same hashing.
#[tokio::test]
async fn signup_hidden_same_answer_for_new_and_existing_email() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        w.user("a@x.test", Role::Member).await;
        let before = w.hasher.calls();
        let taken = w.signup(json!({"email": "A@x.test", "password": NEW_PASSWORD}));
        check_email(taken.await);
        let taken_hashes = w.hasher.calls() - before;
        let before = w.hasher.calls();
        check_email(w.signup(json!({"email": "b@x.test"})).await);
        assert_eq!(w.hasher.calls() - before, taken_hashes);
        assert_eq!(taken_hashes, 1);
        // Neither answer opened a session; the new account exists and waits for its email.
        let b = w.repos.users.get_by_email("b@x.test").await.unwrap();
        assert!(b.email_verified_at.is_none());
        assert!(b.last_login_at.is_none());
        assert_eq!(w.mails(EmailKind::VerifyEmail).await.len(), 1);
    }
}

/// Request 10: the owner is told, with links from `public_url` and no secret in them.
#[tokio::test]
async fn signup_hidden_notifies_existing_owner() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        w.user("a@x.test", Role::Member).await;
        w.mailer.slow.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        check_email(w.signup(json!({"email": "a@x.test"})).await);
        assert!(started.elapsed() < Duration::from_millis(500));
        let notices = w.mails(EmailKind::SignupExisting).await;
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].to, "a@x.test");
        assert_eq!(
            notices[0].subject,
            "Someone tried to sign up with this address"
        );
        let body = &notices[0].text_body;
        assert!(body.contains("https://manthan.test/login\n"));
        assert!(body.contains("https://manthan.test/forgot-password\n"));
        assert!(!body.contains('#'));
        assert_eq!(w.mails(EmailKind::VerifyEmail).await.len(), 0);
    }
}

/// Request 10: nothing about the existing account changes, and the audit entry has no password.
#[tokio::test]
async fn signup_hidden_leaves_existing_account_unchanged() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        let id = w.user("a@x.test", Role::Member).await.uuid();
        let row = w.repos.users.get(id).await.unwrap();
        let hash = w.repos.credentials.get_password_hash(id).await.unwrap();
        w.secs(60);
        let body = json!({"email": "a@x.test", "password": NEW_PASSWORD, "display_name": "Eve"});
        check_email(w.signup(body).await);
        w.svc.drain().await;
        assert_eq!(w.repos.users.get(id).await.unwrap(), row);
        let after = w.repos.credentials.get_password_hash(id).await.unwrap();
        assert_eq!(after, hash);
        assert_eq!(
            code(w.try_login("a@x.test", NEW_PASSWORD, IP).await),
            ErrorCode::InvalidCredentials
        );
        w.login("a@x.test").await;
        assert_eq!(w.audited("user.signup").len(), 0);
        let attempts = w.audited("user.signup_existing");
        assert_eq!(attempts, [json!({"source": "open", "invite_id": null})]);
        let all = serde_json::to_string(
            &w.audit
                .events()
                .iter()
                .map(|e| &e.details)
                .collect::<Vec<_>>(),
        );
        assert!(!all.unwrap().contains(NEW_PASSWORD));
    }
}

/// Request 10: the notice cannot be used to flood somebody's inbox.
#[tokio::test]
async fn signup_hidden_notices_are_rate_limited_per_address() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        w.flags.set("auth.signup.per_ip_limit", json!(0));
        w.user("a@x.test", Role::Member).await;
        for i in 0..6 {
            let ip = format!("192.0.2.{}", 10 + i);
            check_email(w.signup_from(json!({"email": "a@x.test"}), &ip).await);
        }
        assert_eq!(w.mails(EmailKind::SignupExisting).await.len(), 3);
        assert_eq!(w.audited("user.signup_existing").len(), 6);
        w.after(Duration::from_hours(24));
        check_email(w.signup(json!({"email": "a@x.test"})).await);
        assert_eq!(w.mails(EmailKind::SignupExisting).await.len(), 4);
    }
}

/// Request 10: with the flag off, the old answers come back.
#[tokio::test]
async fn signup_hide_off_restores_email_taken() {
    for w in worlds().await {
        w.reveal_existing_accounts();
        w.flags.set("auth.signup.mode", json!("open"));
        w.user("a@x.test", Role::Member).await;
        let taken = w.signup(json!({"email": "a@x.test"})).await.unwrap_err();
        assert_eq!(
            (taken.code, taken.param),
            (ErrorCode::EmailTaken, Some("email"))
        );
        let tokens = created(w.signup(json!({"email": "b@x.test"})).await);
        assert_eq!(w.who(&tokens).await.user.email, "b@x.test");
        assert_eq!(w.mails(EmailKind::SignupExisting).await.len(), 0);
    }
}

/// Request 10, invite-only mode: a taken address spends the invite like a new one would, so that
/// neither the answer nor the use count tells; the account and the redemptions stay as they are.
#[tokio::test]
async fn signup_hidden_invite_for_existing_email() {
    for w in worlds().await {
        w.flags.set("auth.signup.per_ip_limit", json!(0));
        w.user("a@x.test", Role::Member).await;
        for lock in [Value::Null, json!("a@x.test")] {
            let invite = w.invite(json!({"email": lock})).await;
            let body = json!({"email": "a@x.test", "invite_code": invite.code});
            check_email(w.signup(body).await);
            let id = invite.invite.id.uuid();
            assert_eq!(w.repos.invites.get(id).await.unwrap().uses_count, 1);
            assert_eq!(w.repos.invites.redemptions(id).await.unwrap().len(), 0);
            let body = json!({"email": "b@x.test", "invite_code": invite.code});
            assert_eq!(code(w.signup(body).await), ErrorCode::InviteInvalid);
        }
        let new = w.invite(json!({})).await;
        check_email(
            w.signup(json!({"email": "c@x.test", "invite_code": new.code}))
                .await,
        );
        let again = json!({"email": "d@x.test", "invite_code": new.code});
        assert_eq!(code(w.signup(again).await), ErrorCode::InviteInvalid);
        let details = w.audited("user.signup_existing");
        assert_eq!(details.len(), 2);
        assert_eq!(details[0]["source"], "invite");
        assert_eq!(w.mails(EmailKind::SignupExisting).await.len(), 2);
    }
}

/// Request 10: a self sign-up logs in only once verified, and until then the answer is the one a
/// wrong password gets, so signing up and logging in does not tell whether the address was free.
#[tokio::test]
async fn signup_hidden_login_waits_for_verification() {
    for w in worlds().await {
        w.flags.set("auth.signup.mode", json!("open"));
        check_email(w.signup(json!({"email": "b@x.test"})).await);
        let early = w.try_login("b@x.test", PASSWORD, IP).await.unwrap_err();
        let wrong = w.try_login("b@x.test", NEW_PASSWORD, IP).await.unwrap_err();
        assert_eq!((early.code, early.message), (wrong.code, wrong.message));
        assert_eq!(early.code, ErrorCode::InvalidCredentials);
        let reasons = w.audited("auth.login.failure");
        assert_eq!(reasons[0]["reason"], "email_not_verified");
        let token = secret_of(&w.mails(EmailKind::VerifyEmail).await[0]);
        w.svc
            .verify_email(Secret::new(token), meta())
            .await
            .unwrap();
        assert!(w.session("b@x.test").await.user.email_verified);
        // Accounts an admin made are not self sign-ups.
        let body = json!({"email": "c@x.test", "role": "member", "password": PASSWORD});
        let made = w.svc.create_user(&Caller::Cli, request(body), meta());
        made.await.unwrap();
        w.login("c@x.test").await;
    }
}
