//! `serve` with the real services: startup files, auth rules, streaming and shutdown.

use std::time::Duration;

use manthan_auth::Caller;
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::admin::UpdateUserRequest;
use reqwest::Method;
use serde_json::json;

use crate::common::*;

/// The Unix mode; on Windows the mode an owner-only ACL stands for (0700 for a directory, 0600
/// for a file), and 0777 for any other ACL, so the same assertions check both.
fn mode(path: &std::path::Path) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
            .permissions()
            .mode()
            & 0o777
    }
    #[cfg(not(unix))]
    {
        let private =
            manthan_os::fs::is_private(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        match (private, path.is_dir()) {
            (true, true) => 0o700,
            (true, false) => 0o600,
            (false, _) => 0o777,
        }
    }
}

/// T-DATA-01: after `migrate` and one write, the directory is 0700 and the database files 0600.
#[tokio::test]
async fn data_dir_and_db_files_are_owner_only() {
    Box::pin(owner_only()).await;
}

/// The checks of [`data_dir_and_db_files_are_owner_only`].
async fn owner_only() {
    let (tmp, loaded) = config("");
    let mut out = Vec::new();
    manthan_server::commands::migrate(&loaded, &mut out)
        .await
        .unwrap();
    assert!(String::from_utf8(out).unwrap().contains("applied"));
    let running = start(loaded).await;
    user(&running, "owner@example.test", Role::Member).await;
    let data = tmp.path().join("data");
    assert_eq!(mode(&data), 0o700);
    for name in [
        "manthan.db",
        "manthan.db-wal",
        "manthan.db-shm",
        "jwt-ed25519.pem",
    ] {
        assert_eq!(mode(&data.join(name)), 0o600, "{name}");
    }
    running.shutdown().await;
}

/// The umask that [`umask_child`] sets, as octal digits.
#[cfg(unix)]
const UMASK_CHILD: &str = "MANTHAN_SERVER_TEST_UMASK";

/// T-DATA-01: private file modes under permissive umasks. The umask is per process and the
/// tests share one, so each umask runs [`umask_child`] alone in a new test process.
#[cfg(unix)]
#[test]
fn data_dir_and_db_files_are_owner_only_under_any_umask() {
    for umask in ["000", "002", "022"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "serve::umask_child"])
            .env(UMASK_CHILD, umask)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "umask {umask}: {stdout}");
        assert!(
            stdout.contains("1 passed"),
            "umask {umask} ran no test: {stdout}"
        );
    }
}

/// Elsewhere there is no umask; the modes are checked on unix only.
#[cfg(not(unix))]
#[test]
#[ignore = "umask is unix only"]
fn data_dir_and_db_files_are_owner_only_under_any_umask() {}

#[cfg(unix)]
#[tokio::test]
#[ignore = "run by data_dir_and_db_files_are_owner_only_under_any_umask"]
async fn umask_child() {
    use rustix::fs::Mode;
    let Ok(umask) = std::env::var(UMASK_CHILD) else {
        return;
    };
    let mask = match umask.as_str() {
        "000" => Mode::empty(),
        "002" => Mode::WOTH,
        "022" => Mode::WGRP | Mode::WOTH,
        other => panic!("unknown umask {other}"),
    };
    rustix::process::umask(mask);
    // The umask is in force: a new file would be created with every bit the mask leaves.
    let probe = tempfile::tempdir().unwrap();
    let file = probe.path().join("probe");
    std::fs::File::create(&file).unwrap();
    let expected = 0o666 & !mask.bits();
    // `mode_t` is u16 on macOS and u32 on Linux.
    #[allow(clippy::useless_conversion)]
    let expected = u32::from(expected);
    assert_eq!(mode(&file), expected, "umask {umask} is set");
    Box::pin(owner_only()).await;
}

/// T-ADM-05 with the real accounts service: neither yourself nor the last active admin can be
/// demoted, disabled or deleted, over HTTP or from the CLI.
#[tokio::test]
async fn cannot_demote_or_delete_last_admin() {
    let (_tmp, loaded) = config("");
    let running = start(loaded).await;
    let a = user(&running, "a@example.test", Role::Admin).await;
    let a_id = a.user.id.to_string();
    let token = login(&running, "a@example.test").await;

    let path = format!("/admin/users/{a_id}");
    for body in [json!({"role": "member"}), json!({"status": "disabled"})] {
        let (status, answer) = call(&running, Method::PATCH, &path, &token, Some(body)).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["error"]["code"], "invalid_state_change");
    }
    let (status, answer) = call(&running, Method::DELETE, &path, &token, None).await;
    assert_eq!(
        (status, &answer["error"]["code"]),
        (422, &json!("invalid_state_change"))
    );

    // From the CLI, which may act on anyone: still not the last admin.
    let demote = UpdateUserRequest {
        role: Some(Role::Member),
        ..UpdateUserRequest::default()
    };
    let refused = running
        .state
        .accounts
        .update_user(&Caller::Cli, a.user.id, demote.clone(), &meta())
        .await
        .unwrap_err();
    assert_eq!(refused.code.as_str(), "invalid_state_change");
    let refused = running
        .state
        .accounts
        .delete_user(&Caller::Cli, a.user.id, &meta())
        .await
        .unwrap_err();
    assert_eq!(refused.code.as_str(), "invalid_state_change");

    // With a second admin, A may demote B, and then B is no admin.
    let b = user(&running, "b@example.test", Role::Admin).await;
    let path_b = format!("/admin/users/{}", b.user.id);
    let (status, answer) = call(
        &running,
        Method::PATCH,
        &path_b,
        &token,
        Some(json!({"role": "member"})),
    )
    .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["role"], "member");
    let (status, _) = call(&running, Method::GET, "/admin/users", &token, None).await;
    assert_eq!(status, 200, "A is still an admin");
    running.shutdown().await;
}

/// T-KEY-03: a key used once (cache warm), revoked, is refused on the very next request.
#[tokio::test]
async fn api_key_revoke_takes_effect_on_next_request() {
    let (_tmp, loaded) = config("");
    let running = start(loaded).await;
    user(&running, "k@example.test", Role::Member).await;
    let token = login(&running, "k@example.test").await;
    for revoke_as_admin in [false, true] {
        let (status, created) = call(
            &running,
            Method::POST,
            "/v1/me/api-keys",
            &token,
            Some(json!({"name": "cli"})),
        )
        .await;
        assert_eq!(status, 201, "{created}");
        let key = created["key"].as_str().unwrap().to_owned();
        let id = created["id"].as_str().unwrap().to_owned();
        for _ in 0..2 {
            let (status, _) = call(&running, Method::GET, "/v1/models", &key, None).await;
            assert_eq!(status, 200);
        }
        if revoke_as_admin {
            user(&running, "boss@example.test", Role::Admin).await;
            let boss = login(&running, "boss@example.test").await;
            let (status, _) = call(
                &running,
                Method::DELETE,
                &format!("/admin/api-keys/{id}"),
                &boss,
                None,
            )
            .await;
            assert_eq!(status, 204);
        } else {
            let path = format!("/v1/me/api-keys/{id}");
            let (status, _) = call(&running, Method::DELETE, &path, &token, None).await;
            assert_eq!(status, 204);
        }
        let (status, answer) = call(&running, Method::GET, "/v1/models", &key, None).await;
        assert_eq!(status, 401, "{answer}");
        assert_eq!(answer["error"]["code"], "invalid_api_key");
    }
    running.shutdown().await;
}

/// End to end: readiness, a streamed chat through the queue router and the mock model, the
/// metrics listener, the SPA, and a graceful shutdown that refuses new connections.
#[tokio::test]
async fn serve_streams_a_chat_and_shuts_down() {
    let (_tmp, loaded) = config("");
    let running = start(loaded).await;
    let http = reqwest::Client::new();
    let ready = http
        .get(format!("{}/readyz", base(&running)))
        .send()
        .await
        .unwrap();
    assert_eq!(ready.status(), 200);

    user(&running, "s@example.test", Role::Member).await;
    let token = login(&running, "s@example.test").await;
    let body =
        json!({"model": MODEL, "stream": true, "messages": [{"role": "user", "content": "hi"}]});
    let response = http
        .post(format!("{}/v1/chat/completions", base(&running)))
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let kind = response.headers()["content-type"].to_str().unwrap();
    assert!(kind.starts_with("text/event-stream"), "{kind}");
    let text = response.text().await.unwrap();
    assert!(text.trim_end().ends_with("data: [DONE]"), "{text}");

    let metrics = running.metrics_addr.expect("the metrics listener runs");
    let scraped = http
        .get(format!("http://{metrics}/metrics"))
        .send()
        .await
        .unwrap();
    assert_eq!(scraped.status(), 200);
    let scraped = scraped.text().await.unwrap();
    assert!(scraped.contains("manthan_http_requests_total"), "{scraped}");

    let ui = http
        .get(format!("{}/ui/", base(&running)))
        .send()
        .await
        .unwrap();
    assert_eq!(ui.status(), 200);

    let addr = running.addr.unwrap();
    tokio::time::timeout(Duration::from_secs(10), running.shutdown())
        .await
        .expect("shutdown finishes");
    assert!(tokio::net::TcpStream::connect(addr).await.is_err());
}

/// Migrations pending and `auto_migrate` off: `serve` refuses to start and says what to run.
#[tokio::test]
async fn serve_refuses_pending_migrations_without_auto_migrate() {
    let (tmp, _) = config("");
    let file = tmp.path().join("manthan.toml");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replace("auto_migrate = true", "auto_migrate = false");
    std::fs::write(&file, text).unwrap();
    let error =
        manthan_server::serve::start(reload(&file), std::collections::BTreeMap::default(), None)
            .await
            .err()
            .expect("refused");
    assert!(
        error.to_string().contains("manthan-server migrate"),
        "{error}"
    );
}

/// Row 40 (e): plain-text SMTP to a remote host is a startup error.
#[tokio::test]
async fn smtp_without_tls_to_a_remote_host_is_refused_at_startup() {
    let (tmp, _) = config("");
    let file = tmp.path().join("manthan.toml");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str(
        "\n[email]\nmailer = \"smtp\"\nfrom = \"Manthan <noreply@example.test>\"\n\
         [email.smtp]\nhost = \"smtp.example.test\"\ntls = \"none\"\n",
    );
    std::fs::write(&file, text).unwrap();
    let Ok(loaded) = manthan_config::load(&manthan_config::LoadOptions {
        path: Some(file),
        ..Default::default()
    }) else {
        return; // the loader refused it already: also a startup error
    };
    let error = manthan_server::serve::start(loaded, std::collections::BTreeMap::default(), None)
        .await
        .err()
        .expect("refused");
    assert!(error.to_string().contains("tls"), "{error}");
}

/// A mail server that accepts and never answers does not hold shutdown past its deadline
/// (`shutdown_grace` for streams, as much again for cleanup), and usage is flushed before the
/// mail wait.
#[tokio::test]
async fn shutdown_is_bounded_with_a_hanging_mail_server() {
    let smtp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = smtp.local_addr().unwrap().port();
    let hold = tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((socket, _)) = smtp.accept().await {
            open.push(socket); // never greets
        }
    });
    let (_tmp, loaded) = config(&format!(
        "\n[email]\nmailer = \"smtp\"\nfrom = \"Manthan <noreply@example.test>\"\n\
         [email.smtp]\nhost = \"127.0.0.1\"\nport = {port}\ntls = \"none\"\ntimeout = \"60s\"\n"
    ));
    let database = loaded.config.database.clone();
    let running = start(loaded).await;
    user(&running, "m@example.test", Role::Member).await;
    let token = login(&running, "m@example.test").await;
    let body = json!({"model": MODEL, "messages": [{"role": "user", "content": "hi"}]});
    let (status, _) = call(
        &running,
        Method::POST,
        "/v1/chat/completions",
        &token,
        Some(body),
    )
    .await;
    assert_eq!(status, 200);
    let (status, _) = call(
        &running,
        Method::POST,
        "/auth/password/forgot",
        "",
        Some(json!({"email": "m@example.test"})),
    )
    .await;
    assert_eq!(status, 202);

    let started = std::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(15), running.shutdown())
        .await
        .expect("shutdown is bounded");
    // grace 1s for streams (+2s for connections), then 1s for cleanup.
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "{:?}",
        started.elapsed()
    );
    hold.abort();

    let db = manthan_db::Database::connect(&database).await.unwrap();
    let (requests, _tokens) = db
        .repos()
        .usage
        .totals_since(manthan_protocol::time::UnixMillis(0))
        .await
        .unwrap();
    assert_eq!(requests, 1, "the usage row was flushed");
    db.close().await;
}

/// Erasure over HTTP with the real accounts service and repositories.
#[tokio::test]
async fn admin_can_anonymise_a_user_but_not_themselves() {
    let (_tmp, loaded) = config("");
    let running = start(loaded).await;
    let admin = user(&running, "root@example.test", Role::Admin).await;
    let member = user(&running, "erase-me@example.test", Role::Member).await;
    let member_token = login(&running, "erase-me@example.test").await;
    let token = login(&running, "root@example.test").await;

    let own = format!("/admin/users/{}/anonymise", admin.user.id);
    let (status, answer) = call(&running, Method::POST, &own, &token, Some(json!({}))).await;
    assert_eq!(
        (status, &answer["error"]["code"]),
        (422, &json!("invalid_state_change"))
    );

    let path = format!("/admin/users/{}/anonymise", member.user.id);
    let (status, answer) = call(&running, Method::POST, &path, &token, Some(json!({}))).await;
    assert_eq!(status, 204, "{answer}");
    // Sessions are gone, and so is the address.
    let (status, _) = call(&running, Method::GET, "/v1/me", &member_token, None).await;
    assert_eq!(status, 401);
    let (status, view) = call(
        &running,
        Method::GET,
        &format!("/admin/users/{}", member.user.id),
        &token,
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        !view.to_string().contains("erase-me@example.test"),
        "{view}"
    );
    // Again on the erased (soft-deleted) user: still fine.
    let (status, _) = call(&running, Method::POST, &path, &token, Some(json!({}))).await;
    assert_eq!(status, 204);
    let (status, audit) = call(
        &running,
        Method::GET,
        "/admin/audit?action=user.",
        &token,
        None,
    )
    .await;
    assert_eq!(status, 200);
    let actions: Vec<_> = audit["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["action"].as_str())
        .collect();
    assert!(
        actions.contains(&"user.anonymise") && actions.contains(&"user.delete"),
        "{actions:?}"
    );
    running.shutdown().await;
}

/// A person exports their own data and deletes their own account, with the real accounts
/// service and repositories.
#[tokio::test]
async fn a_person_exports_and_deletes_their_own_account() {
    let (_tmp, loaded) = config("[flags.features]\naccount_export = true\naccount_delete = true\n");
    let running = start(loaded).await;
    user(&running, "root@example.test", Role::Admin).await;
    let me = user(&running, "leaving@example.test", Role::Member).await;
    let token = login(&running, "leaving@example.test").await;
    let confirm = json!({"confirm": "Leaving@Example.test"});

    let (status, export) = call(
        &running,
        Method::POST,
        "/v1/me/export",
        &token,
        Some(json!({})),
    )
    .await;
    assert_eq!(status, 200, "{export}");
    assert_eq!(export["object"], "account.export");
    assert_eq!(export["user"]["email"], "leaving@example.test");
    assert!(
        !export["sessions"].as_array().unwrap().is_empty(),
        "{export}"
    );
    let text = export.to_string();
    for secret in ["token_hash", "password_hash", "key_hash", "$argon2"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }

    // A wrong password is refused even with a fresh sign-in.
    let wrong = json!({"confirm": "leaving@example.test", "current_password": "not it"});
    let (status, answer) = call(&running, Method::POST, "/v1/me/delete", &token, Some(wrong)).await;
    assert_eq!(
        (status, &answer["error"]["code"]),
        (401, &json!("invalid_credentials"))
    );

    let (status, answer) = call(
        &running,
        Method::POST,
        "/v1/me/delete",
        &token,
        Some(confirm),
    )
    .await;
    assert_eq!(status, 204, "{answer}");
    let (status, _) = call(&running, Method::GET, "/v1/me", &token, None).await;
    assert_eq!(status, 401, "the session ended");
    let row = running
        .state
        .repos
        .users
        .get(me.user.id.uuid())
        .await
        .unwrap();
    assert!(row.deleted_at.is_some());
    assert!(!row.email.contains("leaving"), "{}", row.email);

    let admin = login(&running, "root@example.test").await;
    let (status, audit) = call(
        &running,
        Method::GET,
        "/admin/audit?action=user.",
        &admin,
        None,
    )
    .await;
    assert_eq!(status, 200);
    let actions: Vec<_> = audit["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["action"].as_str())
        .collect();
    for action in ["user.export", "user.delete", "user.anonymise"] {
        assert!(actions.contains(&action), "{action}: {actions:?}");
    }
    running.shutdown().await;
}
