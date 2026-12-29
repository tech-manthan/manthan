//! The TUI's account and diagnostics commands against a scripted server: `/cost` reads the
//! plan and today's use from `GET /v1/me`, `/doctor` checks readiness, the login, the model,
//! the config file and git, `/status` adds the session to `manthan status`, and `/config`
//! shows where each setting comes from and writes `[ui]` keys.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use manthan_agent_core::AgentConfig;
use manthan_agent_protocol::{ModelRef, PermissionMode, ThreadId, Usage};
use manthan_cli::config::{self, Source};
use manthan_cli::credentials::{self, Login};
use manthan_cli::server::UserInfo;
use manthan_cli::tui::panels::{self, DoctorInput, SessionState};
use manthan_providers::ModelProvider;
use manthan_providers::testing::ScriptedProvider;
use serde_json::json;
use support::{MockServer, Reply, TempDir};
use url::Url;

fn logged_in(home: &TempDir, url: &Url) {
    credentials::put(
        &home.0,
        url,
        Login {
            access_token: "secret-access".into(),
            refresh_token: Some("secret-refresh".into()),
            expires_at: i64::MAX,
            user: UserInfo {
                email: "asha@example.org".into(),
                ..UserInfo::default()
            },
            logged_in_at: 1,
        },
    )
    .unwrap();
}

fn me() -> Reply {
    Reply::json(
        200,
        &json!({
            "id": "usr_1", "object": "user", "email": "asha@example.org",
            "display_name": "Asha", "role": "member", "status": "active", "email_verified": true,
            "plan": {"id": "pln_1", "name": "member", "display_name": "Member", "rpm": 30,
                     "tokens_per_day": 300_000, "concurrent_streams": 2, "max_context": 16384,
                     "max_output_tokens": 4096, "allowed_models": ["*"], "priority_max": "interactive"},
            "usage_today": {"prompt_tokens": 1200, "completion_tokens": 3400, "total_tokens": 4600},
            "created_at": 1, "prompt_logging": false
        }),
    )
}

#[tokio::test]
async fn cost_reads_the_plan_and_what_is_left() {
    let server = MockServer::start(vec![me()]).await;
    let home = TempDir::new("cost");
    let url = Url::parse(&server.url()).unwrap();
    logged_in(&home, &url);
    let account = panels::fetch_account(&home.0, Some(&url)).await;
    let session = Usage {
        input_tokens: 2000,
        output_tokens: 500,
        ..Usage::default()
    };
    let text = panels::usage_lines(session, account.as_ref()).join("\n");
    assert!(text.contains("plan: Member"), "{text}");
    assert!(text.contains("4.6k of 300.0k tokens used"), "{text}");
    assert!(text.contains("295.4k left"), "{text}");
    assert!(text.contains("30 requests a minute"), "{text}");
    assert!(!text.contains("secret"), "never the credentials: {text}");
    let requests = server.requests();
    assert_eq!(requests[0].path, "/v1/me");
    assert_eq!(requests[0].headers["authorization"], "Bearer secret-access");

    // No login: says how to get the limits, no request.
    let other = TempDir::new("cost-none");
    assert!(panels::fetch_account(&other.0, Some(&url)).await.is_none());
    assert!(panels::fetch_account(&other.0, None).await.is_none());
}

fn input(home: &TempDir, server: Option<Url>, model: &str) -> DoctorInput {
    let provider: Arc<dyn ModelProvider> = Arc::new(ScriptedProvider::new("fake", Vec::new()));
    DoctorInput {
        home: home.0.clone(),
        config_path: home.0.join("config.toml"),
        env: Vec::new(),
        server,
        model: Some(ModelRef {
            provider: "fake".into(),
            model: model.into(),
        }),
        provider_problem: None,
        providers: BTreeMap::from([("fake".to_owned(), provider)]),
    }
}

#[tokio::test]
async fn doctor_passes_when_everything_is_right() {
    let server = MockServer::start(vec![Reply::json(200, &json!({"status": "ready"})), me()]).await;
    let home = TempDir::new("doctor-ok");
    let url = Url::parse(&server.url()).unwrap();
    logged_in(&home, &url);
    let checks = panels::doctor(input(&home, Some(url), "fake-model")).await;
    let names: Vec<&str> = checks.iter().map(|c| c.name).collect();
    assert_eq!(
        names,
        ["config file", "server", "login", "model", "sandbox", "git"]
    );
    for c in &checks {
        assert!(c.ok, "{c:?}");
    }
    assert_eq!(server.paths(), ["/readyz", "/v1/me"]);
    let lines = panels::check_lines(&checks);
    assert_eq!(lines.last().unwrap(), "Everything looks right.");
}

#[tokio::test]
async fn doctor_says_what_failed_and_how_to_fix_it() {
    let server = MockServer::start(vec![
        Reply::json(
            503,
            &json!({"error": {"code": "not_ready", "message": "models"}}),
        ),
        Reply::json(
            401,
            &json!({"error": {"code": "invalid_access_token", "message": "no"}}),
        ),
    ])
    .await;
    let home = TempDir::new("doctor-fail");
    std::fs::write(home.0.join("config.toml"), "[ui]\nbogus = 1\n").unwrap();
    let url = Url::parse(&server.url()).unwrap();
    logged_in(&home, &url);
    let checks = panels::doctor(input(&home, Some(url), "missing-model")).await;
    let by_name = |n: &str| checks.iter().find(|c| c.name == n).unwrap().clone();
    assert!(!by_name("config file").ok);
    let server_check = by_name("server");
    assert!(
        !server_check.ok && server_check.detail.contains("503"),
        "{server_check:?}"
    );
    let login = by_name("login");
    assert!(
        !login.ok && login.fix.as_deref() == Some("run /login again"),
        "{login:?}"
    );
    let model = by_name("model");
    assert!(
        !model.ok && model.detail.contains("not offered"),
        "{model:?}"
    );
    let text = panels::check_lines(&checks).join("\n");
    assert!(text.contains("FAIL"), "{text}");
    assert!(text.contains("fix: pick one with /model"), "{text}");
    assert!(!text.contains("secret"), "{text}");

    // An unreachable server and no server at all.
    let home = TempDir::new("doctor-none");
    let checks = panels::doctor(input(&home, None, "fake-model")).await;
    assert!(checks.iter().any(|c| c.name == "server" && !c.ok));
    let dead = Url::parse("http://127.0.0.1:9/").unwrap();
    let checks = panels::doctor(input(&home, Some(dead), "fake-model")).await;
    let server_check = checks.iter().find(|c| c.name == "server").unwrap();
    assert!(
        server_check.detail.contains("could not connect"),
        "{server_check:?}"
    );
    assert!(checks.iter().any(|c| c.name == "login" && !c.ok));
}

#[test]
fn status_adds_the_session_to_manthan_status() {
    let home = TempDir::new("status");
    let url = Url::parse("http://127.0.0.1:9/").unwrap();
    logged_in(&home, &url);
    let mut cfg = AgentConfig::default();
    cfg.server.url = Some(url);
    let config_path = home.0.join("config.toml");
    let base = manthan_cli::login::status(&home.0, &config_path, &cfg, None).unwrap();
    let id = ThreadId::new_v7();
    let state = SessionState {
        session: Some(id),
        model: Some(ModelRef {
            provider: "manthan".into(),
            model: "small".into(),
        }),
        mode: PermissionMode::Plan,
        cwd: home.0.clone(),
        sources: panels::settings_sources(
            &home.0,
            &home.0,
            &config_path,
            &[("MANTHAN_CLI_UI__COLOR".into(), "false".into())],
            &[],
        ),
    };
    let text = panels::status_lines(base, &state).join("\n");
    assert!(text.contains("login:    asha@example.org"), "{text}");
    assert!(text.contains(&format!("session:  {id}")), "{text}");
    assert!(text.contains("in use:   manthan/small"), "{text}");
    assert!(text.contains("mode:     plan"), "{text}");
    assert!(text.contains("environment MANTHAN_CLI_UI__COLOR"), "{text}");
    assert!(text.contains("(not created)"), "{text}");
    assert!(!text.contains("secret"), "{text}");
}

#[test]
fn config_shows_sources_and_sets_ui_keys() {
    let home = TempDir::new("config");
    let path = home.0.join("config.toml");
    std::fs::write(&path, "[ui]\nmultiline = false\n").unwrap();
    let env = vec![("MANTHAN_CLI_UI__COLOR".to_owned(), "false".to_owned())];
    let sets = vec![("MANTHAN_CLI_UI__HISTORY_SIZE".to_owned(), "5".to_owned())];
    let mut all = env.clone();
    all.extend(sets.clone());
    let effective = config::load(&path, all).unwrap();
    let rows = config::sources(&effective, &path, &env, &sets);
    let find = |k: &str| rows.iter().find(|(key, _, _)| key == k).unwrap().clone();
    assert_eq!(find("ui.multiline").2, Source::File);
    assert_eq!(find("ui.color").2, Source::Env);
    assert_eq!(
        find("ui.history_size"),
        ("ui.history_size".into(), "5".into(), Source::Set)
    );
    assert_eq!(find("ui.shell_mode").2, Source::Default);
    let lines = panels::config_lines(&rows, Some("ui."));
    assert!(
        lines
            .iter()
            .all(|l| l.starts_with("ui.") || l.is_empty() || l.starts_with("Later"))
    );

    let value = config::parse_ui_value("ui.shell_mode", "off").unwrap();
    config::set_ui_value(&path, "ui.shell_mode", value).unwrap();
    let reloaded = config::load(&path, Vec::new()).unwrap();
    assert!(!reloaded.ui.shell_mode);
    assert!(!reloaded.ui.multiline, "other keys are kept");
    let err = config::parse_ui_value("server.url", "x")
        .unwrap_err()
        .to_string();
    assert!(err.contains("ui.shell_mode"), "lists the keys: {err}");
    assert!(config::parse_ui_value("ui.history_size", "many").is_err());
}
