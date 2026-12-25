//! Sign-up modes, the waitlist, invite redemption and email verification.

use manthan_e2e::{PASSWORD, Server};
use reqwest::Method;
use serde_json::{Value, json};

/// Unlimited per-IP sign-ups: every request in these tests comes from 127.0.0.1.
const NO_IP_LIMIT: &str = "\n[flags.auth.signup]\nper_ip_limit = 0\n";
/// The same, with the answers from before sign-up hid existing accounts: 201 with a session, 409 `email_taken`.
const REVEALING: &str = "\n[flags.auth.signup]\nper_ip_limit = 0\nhide_existing_accounts = false\n";

fn signup(email: &str, invite: Option<&str>) -> Value {
    let mut body = json!({"email": email, "password": PASSWORD, "token_delivery": "body"});
    if let Some(code) = invite {
        body["invite_code"] = json!(code);
    }
    body
}

async fn invite(server: &Server, admin: &str, body: Value) -> (String, String) {
    let r = server.post("/admin/invites", admin, body).await;
    assert_eq!(r.status, 201, "{}", r.text);
    let code = r.body["code"].as_str().unwrap().to_owned();
    assert!(code.starts_with("mki_"), "{code}");
    let url = r.body["url"].as_str().unwrap();
    assert!(
        url.contains("#invite="),
        "the code travels in the fragment: {url}"
    );
    (code, r.body["id"].as_str().unwrap().to_owned())
}

/// The four modes of `auth.signup.mode`, switched live through the admin API: `invite_only` (the
/// default), `open`, `approval` (sign-up becomes a waitlist entry) and `closed` (even invites are
/// refused), plus the waitlist switch.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn signup_modes_follow_the_flag_live() {
    let server = Server::start(REVEALING).await;
    let (_, admin) = server.admin().await;

    let config = server.get("/auth/config", "").await;
    assert_eq!(config.body["signup_mode"], "invite_only", "{}", config.text);

    // invite_only: no invite, no account.
    let r = server
        .post("/auth/signup", "", signup("a@example.test", None))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "signup_closed"),
        "{}",
        r.text
    );

    // open: an account on the open-sign-up plan, logged in, email not yet verified.
    server
        .set_flag(&admin, "auth.signup.mode", json!("open"))
        .await;
    assert_eq!(
        server.get("/auth/config", "").await.body["signup_mode"],
        "open"
    );
    let r = server
        .post("/auth/signup", "", signup("a@example.test", None))
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    assert!(r.body["access_token"].is_string() && r.body["refresh_token"].is_string());
    assert_eq!(r.body["user"]["email_verified"], false);
    assert_eq!(r.body["user"]["role"], "member");
    assert_eq!(r.body["user"]["plan"]["name"], "free");
    let again = server
        .post("/auth/signup", "", signup("a@example.test", None))
        .await;
    assert_eq!(again.status, 409, "{}", again.text);

    // approval: 202, a pending waitlist entry, no account.
    server
        .set_flag(&admin, "auth.signup.mode", json!("approval"))
        .await;
    let r = server
        .post("/auth/signup", "", signup("w@example.test", None))
        .await;
    assert_eq!(r.status, 202, "{}", r.text);
    assert_eq!(r.body["status"], "waitlisted");
    let login = server
        .post(
            "/auth/login",
            "",
            json!({"email": "w@example.test", "password": PASSWORD, "token_delivery": "body"}),
        )
        .await;
    assert_eq!(
        login.status, 401,
        "the password was discarded: {}",
        login.text
    );
    let entry = server.waitlist_entry(&admin, "w@example.test").await;
    // Approving mails an email-locked invite, which then works.
    let path = format!("/admin/waitlist/{}/approve", entry["id"].as_str().unwrap());
    let r = server.post(&path, &admin, json!({})).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert!(r.body["invite_id"].is_string());
    let code = server.mail_secret("w@example.test", "#invite=").await;
    let r = server
        .post("/auth/signup", "", signup("w@example.test", Some(&code)))
        .await;
    assert_eq!(r.status, 201, "{}", r.text);

    // closed: no sign-up, not even with a valid invite; the waitlist stays open while enabled.
    let (code, _) = invite(&server, &admin, json!({"role": "member"})).await;
    server
        .set_flag(&admin, "auth.signup.mode", json!("closed"))
        .await;
    let r = server
        .post("/auth/signup", "", signup("c@example.test", None))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "signup_closed"),
        "{}",
        r.text
    );
    let r = server
        .post("/auth/signup", "", signup("c@example.test", Some(&code)))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "signup_closed"),
        "{}",
        r.text
    );
    let waitlist = json!({"email": "later@example.test", "display_name": "Later", "message": ""});
    let r = server.post("/auth/waitlist", "", waitlist.clone()).await;
    assert_eq!(r.status, 202, "{}", r.text);
    server
        .set_flag(&admin, "auth.waitlist.enabled", json!(false))
        .await;
    let r = server.post("/auth/waitlist", "", waitlist).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "feature_disabled"),
        "{}",
        r.text
    );

    // Back to invite_only: the invite from before works.
    server
        .set_flag(&admin, "auth.signup.mode", json!("invite_only"))
        .await;
    let r = server
        .post("/auth/signup", "", signup("c@example.test", Some(&code)))
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    server.stop().await;
}

/// Invite redemption: uses are counted, a used-up, revoked or unknown invite is refused, an
/// email-locked invite only works for that address, and the account gets the invite's role and
/// plan. `invite.redeem` is audited.
#[tokio::test]
async fn invite_redemption() {
    let server = Server::start(REVEALING).await;
    let (_, admin) = server.admin().await;

    let (code, invite_id) = invite(&server, &admin, json!({"role": "member", "max_uses": 2})).await;
    for email in ["i1@example.test", "i2@example.test"] {
        let r = server
            .post("/auth/signup", "", signup(email, Some(&code)))
            .await;
        assert_eq!(r.status, 201, "{}", r.text);
        assert_eq!(r.body["user"]["role"], "member");
    }
    let r = server
        .post("/auth/signup", "", signup("i3@example.test", Some(&code)))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "invite_invalid"),
        "{}",
        r.text
    );
    let detail = server
        .get(&format!("/admin/invites/{invite_id}"), &admin)
        .await;
    assert_eq!(detail.body["uses_count"], 2, "{}", detail.text);
    assert_eq!(detail.body["status"], "used_up");
    assert_eq!(detail.body["redemptions"].as_array().map(Vec::len), Some(2));
    assert!(server.audit(&admin, "invite.redeem").await.len() >= 2);

    // Unknown and revoked codes.
    let r = server
        .post(
            "/auth/signup",
            "",
            signup("i4@example.test", Some("mki_00000000000000000000000000")),
        )
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "invite_invalid"),
        "{}",
        r.text
    );
    let (code, id) = invite(&server, &admin, json!({"role": "member"})).await;
    let r = server
        .call(
            Method::DELETE,
            &format!("/admin/invites/{id}"),
            &admin,
            None,
        )
        .await;
    assert_eq!(r.status, 204, "{}", r.text);
    let r = server
        .post("/auth/signup", "", signup("i4@example.test", Some(&code)))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "invite_invalid"),
        "{}",
        r.text
    );

    // Email lock, and the plan of the invite.
    let (code, _) = invite(
        &server,
        &admin,
        json!({"role": "member", "plan": "free", "email": "locked@example.test"}),
    )
    .await;
    let r = server
        .post(
            "/auth/signup",
            "",
            signup("other@example.test", Some(&code)),
        )
        .await;
    assert_eq!(r.status, 403, "{}", r.text);
    let r = server
        .post(
            "/auth/signup",
            "",
            signup("locked@example.test", Some(&code)),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    assert_eq!(r.body["user"]["plan"]["name"], "free");

    // The server ignores a `role` in the sign-up body.
    let (code, _) = invite(&server, &admin, json!({"role": "member"})).await;
    let mut body = signup("sneaky@example.test", Some(&code));
    body["role"] = json!("admin");
    let r = server.post("/auth/signup", "", body).await;
    assert_eq!(r.status, 201, "{}", r.text);
    assert_eq!(r.body["user"]["role"], "member");
    server.stop().await;
}

/// Threat: T-SIGN-05, T-SIGN-01. `signup_unverified_user_cannot_call_models`: a new account is
/// logged in but unverified, and gets 403 `email_not_verified` on model calls and key creation
/// until it follows the mailed link. An admin invite needs an email lock and one use, and its
/// unverified admin is refused on `/admin/*`.
#[tokio::test]
async fn signup_unverified_user_cannot_call_models() {
    let server = Server::start(REVEALING).await;
    let (_, admin) = server.admin().await;
    let (code, _) = invite(&server, &admin, json!({"role": "member"})).await;
    let r = server
        .post("/auth/signup", "", signup("new@example.test", Some(&code)))
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    let token = r.body["access_token"].as_str().unwrap().to_owned();

    let chat = server.chat(&token, "hi").await;
    assert_eq!(
        (chat.status, chat.code().as_str()),
        (403, "email_not_verified"),
        "{}",
        chat.text
    );
    let key = server
        .post("/v1/me/api-keys", &token, json!({"name": "k"}))
        .await;
    assert_eq!(
        (key.status, key.code().as_str()),
        (403, "email_not_verified"),
        "{}",
        key.text
    );

    let secret = server.mail_secret("new@example.test", "#token=").await;
    let r = server
        .post("/auth/verify-email", "", json!({"token": secret}))
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["email_verified"], true);
    // Single use.
    let r = server
        .post("/auth/verify-email", "", json!({"token": secret}))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (400, "invalid_token"),
        "{}",
        r.text
    );
    let chat = server.chat(&token, "hi").await;
    assert_eq!(chat.status, 200, "{}", chat.text);

    // Admin invites: email lock and single use are required.
    let r = server
        .post("/admin/invites", &admin, json!({"role": "admin"}))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (400, "invalid_body"),
        "{}",
        r.text
    );
    let (code, _) = invite(
        &server,
        &admin,
        json!({"role": "admin", "email": "second@example.test", "max_uses": 1}),
    )
    .await;
    let r = server
        .post(
            "/auth/signup",
            "",
            signup("second@example.test", Some(&code)),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    assert_eq!(r.body["user"]["role"], "admin");
    let second = r.body["access_token"].as_str().unwrap().to_owned();
    let r = server.get("/admin/users", &second).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "email_not_verified"),
        "{}",
        r.text
    );
    let secret = server.mail_secret("second@example.test", "#token=").await;
    let r = server
        .post("/auth/verify-email", "", json!({"token": secret}))
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let r = server.get("/admin/users", &second).await;
    assert_eq!(r.status, 200, "{}", r.text);
    server.stop().await;
}

/// T-AUTH-05 (`auth.signup.hide_existing_accounts`, on by default): over HTTP, a new
/// and a taken address get the same status, headers and body, with no session; the owner of the
/// taken one gets a notice with links built from `public_url`, the new one a verification link,
/// and the new account logs in only once verified.
#[tokio::test]
async fn signup_hides_existing_accounts() {
    let server = Server::start(NO_IP_LIMIT).await;
    let (_, admin) = server.admin().await;
    server
        .user(
            "taken@example.test",
            manthan_protocol::manthan::Role::Member,
        )
        .await;
    server
        .set_flag(&admin, "auth.signup.mode", json!("open"))
        .await;
    let taken = server
        .post("/auth/signup", "", signup("taken@example.test", None))
        .await;
    let new = server
        .post("/auth/signup", "", signup("new@example.test", None))
        .await;
    for r in [&taken, &new] {
        assert_eq!(r.status, 202, "{}", r.text);
        assert_eq!(r.body, json!({"status": "check_email"}));
        assert!(r.cookies().is_empty(), "no session");
    }
    let names = |r: &manthan_e2e::Resp| {
        let mut h: Vec<_> = r.headers.keys().map(ToString::to_string).collect();
        h.retain(|n| n != "x-request-id" && n != "date");
        h.sort();
        h
    };
    assert_eq!(names(&taken), names(&new));

    let secret = server.mail_secret("new@example.test", "#token=").await;
    for _ in 0..100 {
        if server
            .mail_log()
            .contains("Someone tried to sign up with this address")
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let log = server.mail_log();
    let notice = log
        .split("--- ")
        .find(|m| m.contains("To: taken@example.test") && m.contains("Someone tried"))
        .unwrap_or_else(|| panic!("no notice:\n{log}"));
    // The links start like the verification link: `{public_url}{ui.base_path}`.
    let verify = log
        .split("--- ")
        .find(|m| m.contains("To: new@example.test"))
        .unwrap();
    let at = verify.find("/verify-email#token=").unwrap();
    let start = verify[..at].rfind("http").unwrap();
    let prefix = &verify[start..at];
    assert!(notice.contains(&format!("{prefix}/login\n")), "{notice}");
    assert!(
        notice.contains(&format!("{prefix}/forgot-password\n")),
        "{notice}"
    );
    assert!(!notice.contains("#token="), "{notice}");

    let login = json!({"email": "new@example.test", "password": manthan_e2e::PASSWORD,
        "token_delivery": "body"});
    let early = server.post("/auth/login", "", login.clone()).await;
    assert_eq!(
        (early.status, early.code().as_str()),
        (401, "invalid_credentials")
    );
    let r = server
        .post("/auth/verify-email", "", json!({"token": secret}))
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let r = server.post("/auth/login", "", login).await;
    assert_eq!(r.status, 200, "{}", r.text);

    let audit = server.audit(&admin, "user.signup_existing").await;
    assert_eq!(audit.len(), 1, "{audit:?}");
    assert!(
        !serde_json::to_string(&audit)
            .unwrap()
            .contains(manthan_e2e::PASSWORD)
    );
    server.stop().await;
}
