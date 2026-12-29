//! `manthan login` / `logout` / token refresh against a mock Manthan Server (device flow,
//! RFC 8628 errors, `/v1/flags`, `/v1/models`, `/auth/refresh`, `/auth/logout`).

mod support;

use std::time::Duration;

use manthan_agent_core::AgentConfig;
use manthan_cli::credentials::{self, Login, StoredLogin};
use manthan_cli::flags::FlagsCache;
use manthan_cli::login::{LoginOptions, login, logout, status};
use manthan_cli::server::UserInfo;
use manthan_providers::TokenSource;
use serde_json::json;
use support::{MockServer, Reply, TempDir};
use url::Url;

fn device_code() -> Reply {
    Reply::json(
        200,
        &json!({
            "device_code": "dev-secret",
            "user_code": "WDJB-MJHT",
            "verification_uri": "http://example.invalid/ui/device",
            "verification_uri_complete": "http://example.invalid/ui/device?user_code=WDJB-MJHT",
            "expires_in": 60,
            "interval": 0,
        }),
    )
}

fn rfc(code: &str) -> Reply {
    Reply::json(400, &json!({"error": code, "error_description": code}))
}

fn token(access: &str, refresh: &str) -> Reply {
    Reply::json(
        200,
        &json!({
            "token_type": "Bearer",
            "access_token": access,
            "expires_in": 900,
            "refresh_token": refresh,
            "user": {"id": "usr_1", "object": "user", "email": "asha@example.org", "role": "member"},
        }),
    )
}

fn options(server: &MockServer, home: &TempDir, model: Option<&str>) -> LoginOptions {
    LoginOptions {
        server: Url::parse(&server.url()).unwrap(),
        client_id: "manthan-cli".into(),
        provider: "manthan".into(),
        model: model.map(str::to_owned),
        config_path: home.0.join("config.toml"),
        slow_down_step: Duration::from_millis(10),
        min_interval: Duration::ZERO,
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // one login, every effect checked
async fn device_flow_stores_tokens_flags_and_model() {
    let server = MockServer::start(vec![
        device_code(),
        rfc("authorization_pending"),
        rfc("slow_down"),
        token("access-1", "refresh-1"),
        Reply::json(
            200,
            &json!({"object": "flags", "etag": "\"f-1\"", "flags": {
                "agent.default_permission_mode": "plan", "features.vision": true}}),
        ),
        Reply::json(200, &json!({"permissions": {"deny": ["WebFetch"]}})),
        Reply::json(
            200,
            &json!({"object": "list", "data": [{"id": "tiny", "object": "model"},
                {"id": "big", "object": "model"}]}),
        ),
    ])
    .await;
    let home = TempDir::new("login");
    let mut out = Vec::new();
    let mut asked = Vec::new();
    let outcome = login(
        &home.0,
        &options(&server, &home, None),
        &AgentConfig::default(),
        &mut out,
        &mut |models: &[String]| {
            asked.extend(models.iter().cloned());
            Some("big".into())
        },
    )
    .await
    .unwrap();
    let printed = String::from_utf8(out).unwrap();
    assert!(printed.contains("WDJB-MJHT"), "{printed}");
    assert!(!printed.contains("dev-secret") && !printed.contains("access-1"));
    assert_eq!(outcome.email, "asha@example.org");
    assert_eq!(outcome.model.as_deref(), Some("big"));
    assert_eq!(outcome.flags, Some(2));
    assert_eq!(asked, vec!["tiny".to_owned(), "big".to_owned()]);

    let requests = server.requests();
    let paths: Vec<_> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/auth/device/code",
            "/auth/device/token",
            "/auth/device/token",
            "/auth/device/token",
            "/v1/flags",
            "/v1/agent/policy",
            "/v1/models"
        ]
    );
    assert_eq!(requests[0].body["client_id"], "manthan-cli");
    assert_eq!(
        requests[1].body["grant_type"],
        "urn:ietf:params:oauth:grant-type:device_code"
    );
    assert_eq!(requests[1].body["device_code"], "dev-secret");
    assert_eq!(requests[4].headers["authorization"], "Bearer access-1");

    let url = Url::parse(&server.url()).unwrap();
    let stored = credentials::get(&home.0, &url).unwrap().unwrap();
    assert_eq!(stored.access_token, "access-1");
    assert_eq!(stored.refresh_token.as_deref(), Some("refresh-1"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(credentials::path(&home.0))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "credentials.json must be owner-only");
    }
    let cache = FlagsCache::load(&home.0, Some(&url));
    assert_eq!(cache.etag.as_deref(), Some("\"f-1\""));
    assert_eq!(
        cache.org_flags().0.default_permission_mode,
        Some(manthan_agent_protocol::PermissionMode::Plan)
    );
    assert_eq!(requests[5].headers["authorization"], "Bearer access-1");
    let policy = manthan_cli::policy::PolicyCache::load(&home.0, Some(&url)).unwrap();
    let policy = policy.settings(&home.0).unwrap().unwrap();
    assert_eq!(policy.permissions.deny, ["WebFetch"]);

    let config = manthan_cli::config::load(&home.0.join("config.toml"), Vec::new()).unwrap();
    assert_eq!(config.server.url, Some(url.clone()));
    assert_eq!(
        config.providers["manthan"].base_url.as_str(),
        format!("{}/v1", server.url())
    );
    assert_eq!(config.model.unwrap().model, "big");

    let lines = status(
        &home.0,
        &home.0.join("config.toml"),
        &manthan_cli::config::load(&home.0.join("config.toml"), Vec::new()).unwrap(),
        None,
    )
    .unwrap();
    let text = lines.join("\n");
    assert!(
        text.contains("asha@example.org") && text.contains("manthan/big"),
        "{text}"
    );
    assert!(!text.contains("access-1"));
}

#[tokio::test]
async fn denied_and_expired_logins_fail_cleanly() {
    for (code, want) in [
        ("access_denied", "denied"),
        ("expired_token", "expired"),
        ("invalid_client", "client id"),
    ] {
        let server = MockServer::start(vec![device_code(), rfc(code)]).await;
        let home = TempDir::new("login-denied");
        let err = login(
            &home.0,
            &options(&server, &home, None),
            &AgentConfig::default(),
            &mut Vec::new(),
            &mut |_: &[String]| None,
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains(want), "{code}: {err}");
        assert!(!credentials::path(&home.0).exists());
    }
}

#[tokio::test]
async fn unreachable_server_says_so() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let home = TempDir::new("login-closed");
    let options = LoginOptions {
        server: Url::parse(&url).unwrap(),
        client_id: "manthan-cli".into(),
        provider: "manthan".into(),
        model: None,
        config_path: home.0.join("config.toml"),
        slow_down_step: Duration::from_millis(10),
        min_interval: Duration::ZERO,
    };
    let err = login(
        &home.0,
        &options,
        &AgentConfig::default(),
        &mut Vec::new(),
        &mut |_: &[String]| None,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("could not connect"), "{err}");
}

fn stored(expires_at: i64) -> Login {
    Login {
        access_token: "old-access".into(),
        refresh_token: Some("old-refresh".into()),
        expires_at,
        user: UserInfo {
            email: "asha@example.org".into(),
            ..UserInfo::default()
        },
        logged_in_at: 1,
    }
}

#[tokio::test]
async fn expired_access_token_is_refreshed_and_saved() {
    let server = MockServer::start(vec![token("new-access", "new-refresh")]).await;
    let home = TempDir::new("refresh");
    let url = Url::parse(&server.url()).unwrap();
    credentials::put(&home.0, &url, stored(1)).unwrap();
    let source = StoredLogin::load(&home.0, &url).unwrap().unwrap();
    assert_eq!(source.token().await.unwrap().expose(), "new-access");
    // Fresh now: no second request.
    assert_eq!(source.token().await.unwrap().expose(), "new-access");
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/auth/refresh");
    assert_eq!(requests[0].body["refresh_token"], "old-refresh");
    assert_eq!(requests[0].body["token_delivery"], "body");
    let saved = credentials::get(&home.0, &url).unwrap().unwrap();
    assert_eq!(saved.refresh_token.as_deref(), Some("new-refresh"));
    assert_eq!(saved.logged_in_at, 1);
}

#[tokio::test]
async fn revoked_refresh_token_asks_to_log_in_again() {
    let server = MockServer::start(vec![Reply::json(
        401,
        &json!({"error": {"code": "invalid_refresh_token", "message": "no"}}),
    )])
    .await;
    let home = TempDir::new("refresh-401");
    let url = Url::parse(&server.url()).unwrap();
    credentials::put(&home.0, &url, stored(i64::MAX)).unwrap();
    let source = StoredLogin::load(&home.0, &url).unwrap().unwrap();
    assert_eq!(source.token().await.unwrap().expose(), "old-access");
    let err = source.refresh().await.unwrap_err().to_string();
    assert!(err.contains("manthan login"), "{err}");
    assert!(!err.contains("old-refresh"));
}

#[tokio::test]
async fn logout_revokes_and_forgets() {
    let server = MockServer::start(vec![Reply::json(204, &json!(null))]).await;
    let home = TempDir::new("logout");
    let url = Url::parse(&server.url()).unwrap();
    credentials::put(&home.0, &url, stored(i64::MAX)).unwrap();
    let mut out = Vec::new();
    assert!(logout(&home.0, &url, &mut out).await.unwrap());
    assert_eq!(server.paths(), vec!["/auth/logout"]);
    assert_eq!(server.requests()[0].body["refresh_token"], "old-refresh");
    assert_eq!(credentials::get(&home.0, &url).unwrap(), None);
    assert!(!logout(&home.0, &url, &mut out).await.unwrap());
}

/// Tests run in parallel threads and several create a `TempDir` with the same name; the clock
/// alone (microseconds on macOS) does not keep them apart.
#[test]
fn temp_dirs_with_the_same_name_are_distinct() {
    let handles: Vec<_> = (0..8)
        .map(|_| std::thread::spawn(|| (0..50).map(|_| TempDir::new("same")).collect::<Vec<_>>()))
        .collect();
    let dirs: Vec<TempDir> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    let unique: std::collections::BTreeSet<_> = dirs.iter().map(|d| d.0.clone()).collect();
    assert_eq!(unique.len(), dirs.len());
}
