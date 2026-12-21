use manthan_db::{Actor, NewAuditRow, Outcome};
use manthan_protocol::manthan::UserStatus;
use pretty_assertions::assert_eq;
use uuid::Uuid;

use super::*;
use crate::service::{DAY, MAX_USER_AGENT};

const WRONG: &str = "not-the-password";

/// T-AUTH-01
#[tokio::test]
async fn auth_login_rate_limited_after_max_failures_per_account() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        for _ in 0..5 {
            let failed = w.try_login("a@x.test", WRONG, IP).await;
            assert_eq!(code(failed), ErrorCode::InvalidCredentials);
        }
        let blocked = w.try_login("a@x.test", PASSWORD, IP).await.unwrap_err();
        assert_eq!(blocked.code, ErrorCode::TooManyAttempts);
        assert_eq!(blocked.retry_after, Some(Duration::from_secs(30)));
        w.secs(30);
        let failed = w.try_login("a@x.test", WRONG, IP).await;
        assert_eq!(code(failed), ErrorCode::InvalidCredentials);
        let blocked = w.try_login("a@x.test", PASSWORD, IP).await.unwrap_err();
        assert_eq!(blocked.retry_after, Some(Duration::from_secs(60)));
        w.secs(60);
        w.login("a@x.test").await;
    }
}

/// T-AUTH-01: a success forgets the failures.
#[tokio::test]
async fn login_success_resets_the_account_backoff() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        for _ in 0..3 {
            for _ in 0..4 {
                let failed = w.try_login("a@x.test", WRONG, IP).await;
                assert_eq!(code(failed), ErrorCode::InvalidCredentials);
            }
            w.login("a@x.test").await;
        }
    }
}

/// T-AUTH-01
#[tokio::test]
async fn auth_login_rate_limited_per_ip() {
    for w in worlds().await {
        for i in 0..20 {
            let failed = w.try_login(&format!("u{i}@x.test"), WRONG, IP).await;
            assert_eq!(code(failed), ErrorCode::InvalidCredentials);
        }
        let blocked = w.try_login("u20@x.test", WRONG, IP).await.unwrap_err();
        assert_eq!(blocked.code, ErrorCode::TooManyAttempts);
        assert!(blocked.retry_after.is_some());
        let other = w.try_login("u20@x.test", WRONG, "198.51.100.1").await;
        assert_eq!(code(other), ErrorCode::InvalidCredentials);
    }
}

/// T-AUTH-01: guesses sent at the same time do not all pass the check.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_guesses_are_counted_one_by_one() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let before = w.hasher.calls();
        let guesses = (0..30).map(|_| w.try_login("a@x.test", WRONG, IP));
        let codes: Vec<_> = join_all(guesses).await.into_iter().map(code).collect();
        let wrong = codes
            .iter()
            .filter(|c| **c == ErrorCode::InvalidCredentials);
        assert_eq!(wrong.count(), 5);
        // Five guesses, and the dummy hash that the first login prepares.
        assert_eq!(w.hasher.calls() - before, 6);
    }
}

/// T-AUTH-02
#[tokio::test]
async fn auth_login_backoff_capped_at_lockout_max() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        // Only the backoff is under test.
        w.flags.set("auth.login.max_failures_per_ip", json!(1000));
        w.flags
            .set("auth.login.max_failures_per_account_global", json!(1000));
        let mut longest = Duration::ZERO;
        for _ in 0..50 {
            let failed = w.try_login("a@x.test", WRONG, IP).await;
            assert_eq!(code(failed), ErrorCode::InvalidCredentials);
            let hashes = w.hasher.calls();
            let next = w.try_login("a@x.test", WRONG, IP).await.unwrap_err();
            if let Some(wait) = next.retry_after {
                assert_eq!(w.hasher.calls(), hashes);
                assert!(wait <= Duration::from_mins(15), "{wait:?}");
                longest = longest.max(wait);
                w.after(wait);
            }
        }
        assert_eq!(longest, Duration::from_mins(15));
    }
}

/// T-AUTH-03
#[tokio::test]
async fn auth_login_rejects_password_over_max_length_before_hashing() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.flags.set("auth.signup.mode", json!("open"));
        let long = "x".repeat(10_000);
        let before = w.hasher.calls();
        let login = w.try_login("a@x.test", &long, IP).await;
        assert_eq!(code(login), ErrorCode::InvalidCredentials);
        let signup = w.signup(json!({"email": "b@x.test", "password": long}));
        assert_eq!(code(signup.await), ErrorCode::PasswordPolicy);
        assert_eq!(w.hasher.calls(), before);
    }
}

/// T-AUTH-04
#[tokio::test]
async fn auth_login_unknown_email_runs_dummy_verify() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        // Prepares the dummy hash.
        let _ = w.try_login("first@x.test", WRONG, IP).await;
        let start = w.hasher.calls();
        let unknown = w.try_login("nobody@x.test", WRONG, IP).await.unwrap_err();
        let middle = w.hasher.calls();
        let known = w.try_login("a@x.test", WRONG, IP).await.unwrap_err();
        assert_eq!(middle - start, 1);
        assert_eq!(w.hasher.calls() - middle, 1);
        assert_eq!(unknown, known);
        assert_eq!(known.code, ErrorCode::InvalidCredentials);
        let junk = w.try_login("not an email", WRONG, IP).await.unwrap_err();
        assert_eq!(junk, known);
        // Addresses without an account are not collected.
        let audit = format!("{:?}", w.audited("auth.login.failure"));
        assert!(!audit.contains("nobody@x.test"), "{audit}");
    }
}

/// T-AUTH-04
#[tokio::test]
async fn auth_login_disabled_account_is_indistinguishable() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let disable = request(json!({"status": UserStatus::Disabled}));
        let disabled = w.svc.update_user(&Caller::Cli, id, disable, meta());
        disabled.await.unwrap();
        let wrong = w.try_login("a@x.test", WRONG, IP).await.unwrap_err();
        let right = w.try_login("a@x.test", PASSWORD, IP).await.unwrap_err();
        assert_eq!(wrong, right);
        assert_eq!(right.code, ErrorCode::InvalidCredentials);
        let reasons = w.audited("auth.login.failure");
        assert_eq!(reasons.last().unwrap()["reason"], "disabled");
    }
}

/// T-AUTH-08
#[tokio::test]
async fn login_ipv6_addresses_in_one_64_share_a_bucket() {
    for w in worlds().await {
        for i in 1..=20 {
            let ip = format!("2001:db8:1:2::{i:x}");
            let failed = w.try_login(&format!("u{i}@x.test"), WRONG, &ip).await;
            assert_eq!(code(failed), ErrorCode::InvalidCredentials);
        }
        let blocked = w.try_login("v@x.test", WRONG, "2001:db8:1:2:ffff::1").await;
        assert_eq!(code(blocked), ErrorCode::TooManyAttempts);
        let other = w.try_login("v@x.test", WRONG, "2001:db8:1:3::1").await;
        assert_eq!(code(other), ErrorCode::InvalidCredentials);
    }
}

async fn fail_from_fifty_networks(w: &World, email: &str) {
    for i in 0..50 {
        let ip = format!("2001:db8:0:{i:x}::1");
        let failed = w.try_login(email, WRONG, &ip).await;
        assert_eq!(code(failed), ErrorCode::InvalidCredentials);
    }
}

/// T-AUTH-08
#[tokio::test]
async fn login_global_failures_require_captcha() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.flags.set("auth.signup.captcha", json!("turnstile"));
        let login = |email: &str, password: &str, token: Option<&str>| {
            let body = json!({"email": email, "password": password, "captcha_token": token});
            w.svc.login(request(body), from_ip("203.0.113.9"))
        };
        for email in ["a@x.test", "nobody@x.test"] {
            fail_from_fifty_networks(&w, email).await;
            let missing = login(email, PASSWORD, None).await;
            assert_eq!(code(missing), ErrorCode::CaptchaFailed);
            let rejected = login(email, PASSWORD, Some("bad")).await;
            assert_eq!(code(rejected), ErrorCode::CaptchaFailed);
        }
        let unknown = login("nobody@x.test", PASSWORD, Some("solved")).await;
        assert_eq!(code(unknown), ErrorCode::InvalidCredentials);
        login("a@x.test", PASSWORD, Some("solved")).await.unwrap();
        // Never a lockout: the limit ends with its window.
        w.after(DAY);
        login("a@x.test", PASSWORD, None).await.unwrap();
    }
}

/// T-AUTH-08
#[tokio::test]
async fn login_global_limit_without_captcha_keeps_known_ips_working() {
    for mut w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        w.login("a@x.test").await;
        // What the real sink writes; needed after the restart below.
        let login = NewAuditRow {
            id: Uuid::now_v7(),
            occurred_at: w.now(),
            actor: Actor::User(id.uuid()),
            action: "auth.login.success".to_owned(),
            target_kind: "user".to_owned(),
            target_id: id.to_string(),
            outcome: Outcome::Success,
            ip: IP.to_owned(),
            user_agent: String::new(),
            request_id: String::new(),
            details: json!({}),
        };
        w.repos.audit.insert(login).await.unwrap();
        for restarted in [false, true] {
            if restarted {
                w.restart();
            }
            fail_from_fifty_networks(&w, "a@x.test").await;
            for _ in 0..3 {
                w.login("a@x.test").await;
            }
            // Strangers share one attempt per 30 s.
            let first = w.try_login("a@x.test", WRONG, "203.0.113.1").await;
            assert_eq!(code(first), ErrorCode::InvalidCredentials);
            let second = w.try_login("a@x.test", PASSWORD, "203.0.113.2").await;
            assert_eq!(code(second), ErrorCode::TooManyAttempts);
            w.secs(30);
            let third = w.try_login("a@x.test", PASSWORD, "203.0.113.2").await;
            third.unwrap();
        }
    }
}

#[tokio::test]
async fn login_can_be_turned_off() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.flags.set("auth.providers.password.enabled", json!(false));
        let off = w.try_login("a@x.test", PASSWORD, IP).await;
        assert_eq!(code(off), ErrorCode::FeatureDisabled);
    }
}

/// T-AUTH-01: a failure is counted even if the client hangs up before the answer.
#[tokio::test]
async fn a_dropped_request_still_counts() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        for _ in 0..5 {
            let mut login = Box::pin(w.try_login("a@x.test", WRONG, IP));
            let polled = std::future::poll_fn(|cx| {
                std::task::Poll::Ready(login.as_mut().poll(cx).is_ready())
            });
            assert!(!polled.await);
            drop(login);
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while w.audited("auth.login.failure").len() < 5 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let blocked = w.try_login("a@x.test", PASSWORD, IP).await;
        assert_eq!(code(blocked), ErrorCode::TooManyAttempts);
    }
}

#[tokio::test]
async fn long_user_agents_are_cut() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let mut meta = meta().clone();
        meta.user_agent = "é".repeat(1000);
        let body = json!({"email": "a@x.test", "password": PASSWORD});
        w.svc.login(request(body), &meta).await.unwrap();
        let stored = w.audit.events().pop().unwrap().user_agent.unwrap();
        assert_eq!(stored.len(), MAX_USER_AGENT);
    }
}
