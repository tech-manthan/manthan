//! `manthan mcp add|list|get|remove` through the binary, and the session's server list:
//! every scope, plugin servers under the `plugin` scope, project servers waiting for approval,
//! and the switch that keeps MCP off.

#![allow(clippy::too_many_lines)] // a test walks the commands one after another

mod support;

use std::path::Path;
use std::process::Output;

use manthan_agent_core::AgentConfig;
use manthan_cli::project::Project;
use manthan_extensibility::plugins::PluginMcp;
use manthan_mcp::SkipReason;
use manthan_settings::EffectiveSettings;
use manthan_store::ManthanHome;
use serde_json::json;
use support::TempDir;

async fn manthan(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_manthan"))
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(support::system_env())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("MANTHAN_CLI_HOME", home.join(".manthan"))
        .env("NO_COLOR", "1")
        .output()
        .await
        .unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[tokio::test]
async fn add_list_get_and_remove() {
    let home = TempDir::new("mcp-home");
    let repo = TempDir::new("mcp-repo");
    std::fs::create_dir_all(home.0.join(".manthan")).unwrap();
    std::fs::create_dir_all(repo.0.join(".git")).unwrap();
    let (h, r) = (&home.0, &repo.0);

    let out = manthan(h, r, &["mcp", "list"]).await;
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("No MCP servers"));

    let out = manthan(
        h,
        r,
        &[
            "mcp",
            "add",
            "files",
            "-e",
            "TOKEN=${MY_TOKEN}",
            "--",
            "fs-server",
            "--root",
            ".",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("Added files (stdio: fs-server --root .) to the local scope."));
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(r.join(".manthan/mcp.local.json")).unwrap())
            .unwrap();
    assert_eq!(
        written["mcpServers"]["files"]["env"]["TOKEN"],
        json!("${MY_TOKEN}")
    );

    let out = manthan(
        h,
        r,
        &[
            "mcp",
            "add",
            "docs",
            "-s",
            "user",
            "--url",
            "http://127.0.0.1:9/mcp",
            "-H",
            "X-Team: core",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out));
    assert!(h.join(".manthan/mcp.json").exists());

    // The same name again without --replace is refused.
    let out = manthan(
        h,
        r,
        &[
            "mcp",
            "add",
            "docs",
            "-s",
            "user",
            "--url",
            "http://127.0.0.1:9/other",
        ],
    )
    .await;
    assert!(!out.status.success());

    let out = manthan(h, r, &["mcp", "list"]).await;
    let t = text(&out);
    assert!(
        t.contains("files  [local]  stdio: fs-server --root .")
            && t.contains("docs  [user]  http: http://127.0.0.1:9/mcp"),
        "{t}"
    );

    let out = manthan(h, r, &["mcp", "get", "docs"]).await;
    let t = text(&out);
    assert!(
        t.contains("scope: user") && t.contains("header: X-Team: …") && !t.contains("core"),
        "{t}"
    );
    let out = manthan(h, r, &["mcp", "get", "files"]).await;
    assert!(text(&out).contains("env: TOKEN=…") && !text(&out).contains("MY_TOKEN"));

    let out = manthan(h, r, &["mcp", "get", "nothing"]).await;
    assert!(!out.status.success() && text(&out).contains("no MCP server named nothing"));
    let out = manthan(h, r, &["mcp", "add", "bad", "-s", "galaxy", "--", "x"]).await;
    assert!(!out.status.success() && text(&out).contains("use user, project or local"));
    let out = manthan(h, r, &["mcp", "add", "empty"]).await;
    assert!(!out.status.success() && text(&out).contains("give --url URL"));
    let out = manthan(h, r, &["mcp", "add", "a__b", "--", "x"]).await;
    assert!(!out.status.success());
    let out = manthan(
        h,
        r,
        &[
            "mcp",
            "add",
            "h",
            "--url",
            "http://127.0.0.1:9/",
            "-H",
            "no-colon",
        ],
    )
    .await;
    assert!(!out.status.success() && text(&out).contains("expected KEY:VALUE"));

    let out = manthan(h, r, &["mcp", "remove", "files"]).await;
    assert!(out.status.success() && text(&out).contains("Removed files from the local scope."));
    let out = manthan(h, r, &["mcp", "remove", "files"]).await;
    assert!(!out.status.success());
    let out = manthan(h, r, &["mcp", "login", "docs", "--timeout", "1"]).await;
    // Nothing listens on that port: the probe fails plainly.
    assert!(!out.status.success(), "{}", text(&out));
}

#[test]
fn session_servers_cover_every_scope() {
    let home = TempDir::new("mcp-session-home");
    let repo = TempDir::new("mcp-session-repo");
    std::fs::create_dir_all(repo.0.join(".manthan")).unwrap();
    std::fs::write(
        home.0.join("mcp.json"),
        r#"{"mcpServers": {"mine": {"command": "a"}}}"#,
    )
    .unwrap();
    std::fs::write(
        repo.0.join(".manthan/mcp.json"),
        r#"{"mcpServers": {"shared": {"command": "b"}}}"#,
    )
    .unwrap();
    let home = ManthanHome::new(&home.0);
    let project = Project {
        root: repo.0.clone(),
        cwd: repo.0.clone(),
    };
    let plugins = vec![PluginMcp {
        plugin: "tools@local".into(),
        root: repo.0.clone(),
        servers: json!({"lint": {"command": "c"}})
            .as_object()
            .unwrap()
            .clone(),
    }];
    let mut config = AgentConfig::default();
    let settings = EffectiveSettings::default();
    let mut warnings = Vec::new();

    // Off by default.
    assert!(
        manthan_cli::tui::mcp::session_setup(
            &config,
            &settings,
            &home,
            &project,
            true,
            &plugins,
            None,
            &mut warnings
        )
        .is_none()
    );

    config.mcp.enabled = true;
    let setup = manthan_cli::tui::mcp::session_setup(
        &config,
        &settings,
        &home,
        &project,
        true,
        &plugins,
        None,
        &mut warnings,
    )
    .unwrap();
    let names: Vec<(String, &str)> = setup
        .servers
        .iter()
        .map(|s| (s.name.clone(), manthan_mcp::scope_name(s.scope)))
        .collect();
    assert!(names.contains(&("mine".into(), "user")), "{names:?}");
    assert!(names.contains(&("lint".into(), "plugin")), "{names:?}");
    // A project server waits for approval.
    assert!(
        setup
            .skipped
            .iter()
            .any(|s| s.server.name == "shared" && s.reason == SkipReason::NeedsApproval)
    );
    assert_eq!(setup.roots, std::slice::from_ref(&repo.0));
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[tokio::test]
async fn the_sandbox_is_prepared_only_when_switched_on() {
    let home = TempDir::new("mcp-sandbox-home");
    let repo = TempDir::new("mcp-sandbox-repo");
    let home = ManthanHome::new(&home.0);
    let project = Project {
        root: repo.0.clone(),
        cwd: repo.0.clone(),
    };
    let mut config = AgentConfig::default();
    let settings = EffectiveSettings::default();
    let mut warnings = Vec::new();
    assert!(
        manthan_cli::tui::mcp::prepare_sandbox(&config, &settings, &home, &project, &mut warnings)
            .await
            .is_none()
    );
    config.sandbox.enabled = true;
    let prepared =
        manthan_cli::tui::mcp::prepare_sandbox(&config, &settings, &home, &project, &mut warnings)
            .await;
    // Where the platform has a sandbox it starts; elsewhere the session says why it runs without.
    if cfg!(target_os = "macos") {
        let (session, _) = prepared.expect("sandbox-exec is part of macOS");
        assert!(manthan_agent_core::sandbox::hook_wrapper(&session).is_some());
        session.stop().await;
    } else if prepared.is_none() {
        assert!(
            !warnings.is_empty() || !cfg!(target_os = "linux"),
            "{warnings:?}"
        );
    }
}
