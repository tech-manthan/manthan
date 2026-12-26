//! Golden files of every template: `golden/<name>.txt` and `golden/<name>.html`. Run with
//! `UPDATE_GOLDEN=1` to rewrite them after a deliberate change, then review the diff.

use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::html::escape;
use super::{Brand, Composer};
use crate::EmailMessage;

const LINK: &str = "https://manthan.example.test/ui/reset-password#token=SECRET-1";

fn golden(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/emails/golden")
        .join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (run with UPDATE_GOLDEN=1)", path.display()));
    assert_eq!(expected.replace("\r\n", "\n"), actual, "{name}");
}

fn all(c: &Composer<'_>) -> Vec<(&'static str, EmailMessage)> {
    let to = "asha@example.test";
    vec![
        ("verify", c.verify(to, LINK)),
        (
            "signup_existing",
            c.signup_existing(
                to,
                "https://manthan.example.test/ui/login",
                "https://manthan.example.test/ui/forgot-password",
            ),
        ),
        ("reset", c.reset(to, LINK)),
        ("invite", c.invite(to, LINK)),
        ("waitlist_approved", c.waitlist_approved(to, LINK)),
        (
            "api_key_created",
            c.api_key_created(
                to,
                "laptop <script>",
                "mk_AbCd...",
                "2026-12-19 08:00 UTC",
                "198.51.100.7",
            ),
        ),
        (
            "admin_created",
            c.admin_created(to, "ravi@example.test", "2026-12-19 08:00 UTC"),
        ),
        (
            "test",
            c.test(to, "admin@example.test", "2026-12-19 08:00 UTC"),
        ),
        (
            "budget_alert",
            c.budget_alert(
                to,
                "Acme <Labs>",
                4_100_000,
                5_000_000,
                80,
                "2026-12-19 08:00 UTC",
            ),
        ),
    ]
}

#[test]
fn every_template_matches_its_golden_text_and_html() {
    let brand = Brand::default();
    for (name, mail) in all(&Composer::new(&brand, true)) {
        golden(&format!("{name}.txt"), &mail.text_body);
        golden(&format!("{name}.html"), mail.html_body.as_deref().unwrap());
    }
}

#[test]
fn html_carries_the_same_links_and_no_remote_content() {
    let brand = Brand::default();
    for (name, mail) in all(&Composer::new(&brand, true)) {
        let html = mail.html_body.unwrap();
        for line in mail.text_body.lines().filter(|l| l.starts_with("https://")) {
            assert!(
                html.contains(&format!("href=\"{}\"", escape(line))),
                "{name}"
            );
        }
        // Only links from the text, nothing loaded: no images, fonts, styles or scripts.
        for banned in ["<img", "<script", "<link", "@import", "url(", "<style"] {
            assert!(!html.contains(banned), "{name}: {banned}");
        }
        let hrefs = html.matches("href=\"").count();
        let links = mail
            .text_body
            .lines()
            .filter(|l| l.starts_with("https://"))
            .count();
        assert_eq!(
            hrefs,
            links * 2,
            "{name}: a button and a copyable link each"
        );
        assert!(html.contains("<html lang=\"en\">"), "{name}");
        assert!(html.contains("role=\"presentation\""), "{name}");
    }
}

#[test]
fn secrets_stay_in_the_fragment() {
    let brand = Brand::default();
    let mail = Composer::new(&brand, true).reset("a@example.test", LINK);
    let html = mail.html_body.unwrap();
    assert!(html.contains("reset-password#token=SECRET-1"));
    assert!(!html.contains("?token="));
    assert!(mail.text_body.contains(LINK));
}

#[test]
fn values_are_escaped_and_the_brand_is_used() {
    let brand = Brand {
        product_name: "Acme & <Co>".to_owned(),
        accent: "#0A7CFF".to_owned(),
    };
    let c = Composer::new(&brand, true);
    let mail = c.api_key_created(
        "a@example.test",
        "\"><img src=x onerror=alert(1)>",
        "mk_x...",
        "now",
        "",
    );
    let html = mail.html_body.unwrap();
    assert!(!html.contains("<img"), "{html}");
    assert!(html.contains("&quot;&gt;&lt;img src=x onerror=alert(1)&gt;"));
    assert!(html.contains("Acme &amp; &lt;Co&gt;"));
    assert!(html.contains("background-color:#0A7CFF"));
    assert!(mail.text_body.contains("your Acme & <Co> account"));
    assert!(mail.text_body.contains("From: the server"));
    let invite = c.invite("a@example.test", "javascript:alert(1)");
    assert!(!invite.html_body.unwrap().contains("href=\"javascript"));
    assert_eq!(invite.subject, "Your invitation to Acme & <Co>");
}

#[test]
fn a_bad_accent_falls_back_to_the_default() {
    let brand = Brand {
        accent: "red;background:url(x)".to_owned(),
        ..Brand::default()
    };
    let html = Composer::new(&brand, true)
        .test("a@example.test", "b@example.test", "now")
        .html_body
        .unwrap();
    assert!(!html.contains("url(x)"));
    assert!(html.contains("background-color:#FF5B1F"));
}

#[test]
fn the_flag_off_sends_plain_text_only() {
    let brand = Brand::default();
    let mail = Composer::new(&brand, false).verify("a@example.test", LINK);
    assert_eq!(mail.html_body, None);
    assert_eq!(
        mail.text_body,
        format!(
            "Confirm this email address to finish setting up your Manthan account:\n\n{LINK}\n\n\
             If you did not sign up, ignore this message."
        )
    );
}

#[test]
fn numbers_are_grouped_by_thousands() {
    assert_eq!(super::grouped(0), "0");
    assert_eq!(super::grouped(999), "999");
    assert_eq!(super::grouped(1_000), "1,000");
    assert_eq!(super::grouped(4_100_000), "4,100,000");
}
