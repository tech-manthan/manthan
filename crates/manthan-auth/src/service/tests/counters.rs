//! The account counters reach the process's metrics registry, with fixed labels only.

use std::sync::OnceLock;

use manthan_telemetry::Metrics;
use pretty_assertions::assert_eq;

use super::*;

/// The process-wide registry: the service counts in its own tasks, so a local recorder would
/// not see them. Tests run in parallel, so each compares the value before and after.
fn registry() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| {
        let metrics = Metrics::new([]);
        assert!(metrics.install(), "another recorder is installed");
        metrics
    })
}

fn value(series: &str) -> u64 {
    let text = registry().render();
    text.lines()
        .find_map(|line| line.strip_prefix(series)?.strip_prefix(' '))
        .map_or(0, |v| v.parse().unwrap())
}

#[tokio::test]
async fn refused_sign_ins_signups_and_captcha_checks_are_counted() {
    let wrong = r#"manthan_login_failures_total{method="password",reason="invalid_credentials"}"#;
    let open = r#"manthan_signups_total{method="open"}"#;
    let missing = r#"manthan_captcha_checks_total{result="missing"}"#;
    let passed = r#"manthan_captcha_checks_total{result="passed"}"#;
    registry();
    let before = [wrong, open, missing, passed].map(value);
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let failed = w.try_login("a@x.test", "not-the-password", IP).await;
        assert_eq!(code(failed), ErrorCode::InvalidCredentials);
        w.flags.set("auth.signup.mode", json!("open"));
        w.flags.set("auth.signup.captcha", json!("turnstile"));
        let refused = w.signup(json!({"email": "b@x.test"})).await;
        assert_eq!(code(refused), ErrorCode::CaptchaFailed);
        let body = json!({"email": "b@x.test", "captcha_token": "solved"});
        w.signup(body).await.unwrap();
    }
    let after = [wrong, open, missing, passed].map(value);
    for (i, series) in [wrong, open, missing, passed].iter().enumerate() {
        // Two worlds, once each; other tests may add more.
        assert!(
            after[i] >= before[i] + 2,
            "{series}: {} -> {}",
            before[i],
            after[i]
        );
    }
    let text = registry().render();
    assert!(!text.contains("x.test"), "{text}");
}
