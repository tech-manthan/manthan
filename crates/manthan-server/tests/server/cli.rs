//! The commands besides `serve`.

use std::collections::BTreeMap;

use manthan_db::{AuditQuery, Database, PageReq};
use manthan_server::cli::{AdminCommand, FlagsCommand};
use manthan_server::commands;

use crate::common::*;

async fn out_of<F, Fut>(run: F) -> String
where
    F: FnOnce(Vec<u8>) -> Fut,
    Fut: Future<Output = Vec<u8>>,
{
    String::from_utf8(run(Vec::new()).await).unwrap()
}

#[tokio::test]
async fn migrate_then_up_to_date() {
    let (_tmp, loaded) = config("");
    let mut first = Vec::new();
    commands::migrate(&loaded, &mut first).await.unwrap();
    let first = String::from_utf8(first).unwrap();
    assert!(first.contains("applied 0001_init"), "{first}");
    let mut second = Vec::new();
    commands::migrate(&loaded, &mut second).await.unwrap();
    assert_eq!(
        String::from_utf8(second).unwrap(),
        "the database is up to date\n"
    );
}

#[tokio::test]
async fn flags_set_explain_and_clear_are_audited_as_cli() {
    let (tmp, loaded) = config("");
    let file = tmp.path().join("manthan.toml");
    let flags = |command| {
        let loaded = reload(&file);
        async move {
            let mut out = Vec::new();
            commands::flags(loaded, BTreeMap::new(), command, &mut out)
                .await
                .map(|()| String::from_utf8(out).unwrap())
        }
    };
    drop(loaded);
    let set = flags(FlagsCommand::Set {
        key: "auth.signup.mode".into(),
        value: "open".into(),
        note: "testing".into(),
    })
    .await
    .unwrap();
    assert!(set.starts_with("auth.signup.mode = \"open\""), "{set}");
    let explained = flags(FlagsCommand::Explain {
        key: "auth.signup.mode".into(),
        user: None,
    })
    .await
    .unwrap();
    let explained: serde_json::Value = serde_json::from_str(&explained).unwrap();
    assert_eq!(explained["source"], "override");
    assert_eq!(explained["value"], "open");
    let listed = flags(FlagsCommand::List {
        prefix: "auth.signup.mode".into(),
    })
    .await
    .unwrap();
    assert_eq!(listed, "auth.signup.mode = \"open\"  [override]\n");
    let wrong = flags(FlagsCommand::Set {
        key: "auth.signup.mode".into(),
        value: "wide_open".into(),
        note: String::new(),
    })
    .await
    .unwrap_err();
    assert!(
        wrong.to_string().starts_with("invalid_flag_value"),
        "{wrong}"
    );
    let unknown = flags(FlagsCommand::Get {
        key: "no.such.flag".into(),
    })
    .await
    .unwrap_err();
    assert!(
        unknown.to_string().starts_with("flag_not_found"),
        "{unknown}"
    );
    flags(FlagsCommand::Clear {
        key: "auth.signup.mode".into(),
    })
    .await
    .unwrap();
    let got = flags(FlagsCommand::Get {
        key: "auth.signup.mode".into(),
    })
    .await
    .unwrap();
    let got: serde_json::Value = serde_json::from_str(&got).unwrap();
    assert_eq!(got["source"], "default");

    let config = reload(&file).config;
    let db = Database::connect(&config.database).await.unwrap();
    let audit = db
        .repos()
        .audit
        .list(
            AuditQuery {
                action_prefix: Some("flag.override".into()),
                ..AuditQuery::default()
            },
            PageReq {
                limit: 50,
                after: None,
            },
        )
        .await
        .unwrap();
    let actions: Vec<_> = audit
        .items
        .iter()
        .map(|r| (r.action.as_str(), r.actor.kind()))
        .collect();
    assert_eq!(
        actions,
        [("flag.override.clear", "cli"), ("flag.override.set", "cli")]
    );
    db.close().await;
}

#[tokio::test]
async fn admin_create_user_invite_and_reset_password() {
    let (tmp, _) = config("");
    let file = tmp.path().join("manthan.toml");
    let admin = |command, stdin: &'static str| {
        let loaded = reload(&file);
        async move {
            let mut out = Vec::new();
            let mut input = stdin.as_bytes();
            commands::admin(loaded, BTreeMap::new(), command, &mut input, &mut out)
                .await
                .map(|()| String::from_utf8(out).unwrap())
        }
    };
    let created = admin(
        AdminCommand::CreateUser {
            email: "Root@Example.test".into(),
            name: Some("Root".into()),
            admin: true,
            plan: None,
            password_stdin: true,
        },
        "correct-horse-battery-9\n",
    )
    .await
    .unwrap();
    assert!(created.starts_with("created usr_"), "{created}");
    let invite = admin(
        AdminCommand::Invite {
            role: "member".into(),
            plan: None,
            max_uses: Some(2),
            expires_in: Some("1d".into()),
            email: None,
            note: Some("cli".into()),
        },
        "",
    )
    .await
    .unwrap();
    assert!(invite.contains("code: mki_"), "{invite}");
    assert!(invite.contains("/ui/signup#invite=mki_"), "{invite}");
    let reset = admin(
        AdminCommand::ResetPassword {
            email: "root@example.test".into(),
        },
        "",
    )
    .await
    .unwrap();
    assert!(reset.contains("mail.log"), "{reset}");
    // The reset mail was drained to the log before the command returned (row 40 b).
    let mail = std::fs::read_to_string(tmp.path().join("data/mail.log")).unwrap();
    assert!(mail.contains("reset-password#token="), "{mail}");
    let missing = admin(
        AdminCommand::ResetPassword {
            email: "nobody@example.test".into(),
        },
        "",
    )
    .await
    .unwrap_err();
    assert!(missing.to_string().contains("no user"), "{missing}");
}

#[tokio::test]
async fn doctor_passes_on_a_migrated_setup_and_version_prints() {
    let (_tmp, loaded) = config("");
    commands::migrate(&loaded, &mut Vec::new()).await.unwrap();
    let mut out = Vec::new();
    commands::doctor(&loaded, &mut out).await.unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("[ok  ] database: reachable, migrations applied"),
        "{out}"
    );
    assert!(!out.contains("FAIL"), "{out}");
    let version = out_of(|mut v| async move {
        commands::version(&mut v).unwrap();
        v
    })
    .await;
    assert!(version.starts_with("manthan-server "));
}

#[tokio::test]
async fn doctor_fails_on_pending_migrations_and_open_data_dir() {
    let (tmp, loaded) = config("");
    std::fs::create_dir_all(tmp.path().join("data")).unwrap();
    let data = tmp.path().join("data");
    std::fs::set_permissions(&data, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut out = Vec::new();
    let result = commands::doctor(&loaded, &mut out).await;
    let out = String::from_utf8(out).unwrap();
    assert!(result.is_err(), "{out}");
    assert!(out.contains("[FAIL] data.dir"), "{out}");
    assert!(out.contains("pending migration"), "{out}");
}

/// `models …` (1.K): the flags gate it as in the API; nothing is fetched for these commands.
#[tokio::test]
async fn models_commands_follow_the_catalog_flags() {
    use manthan_server::cli::{InstallArgs, ModelArgs, ModelsCommand};
    let run = |extra: &'static str, command: ModelsCommand| async move {
        let (tmp, loaded) = config(extra);
        let mut out = Vec::new();
        let result = commands::catalog(loaded, BTreeMap::new(), command, &mut out).await;
        drop(tmp);
        result
            .map(|()| String::from_utf8(out).unwrap())
            .map_err(|e| e.to_string())
    };
    let off = run("", ModelsCommand::Curated).await.unwrap_err();
    assert!(off.starts_with("feature_disabled"), "{off}");
    let on = "[flags.models.catalog]\nenabled = true\n[flags.models.ollama]\nimport_enabled = true\n[catalog.ollama]\ndir = \"/nonexistent/manthan-test-ollama\"\n";
    let curated = run(on, ModelsCommand::Curated).await.unwrap();
    assert!(curated.lines().count() >= 3, "{curated}");
    let listed = run(on, ModelsCommand::OllamaList).await.unwrap();
    assert!(listed.starts_with("No Ollama store found"), "{listed}");
    let install = ModelsCommand::Install(InstallArgs {
        repo: "o/r".into(),
        files: vec!["m.gguf".into()],
        revision: None,
        mmproj: None,
        model: ModelArgs {
            name: "m".into(),
            display_name: None,
            capabilities: None,
            ctx_size: None,
            parallel: None,
            max_output_tokens: None,
            accept_license: false,
        },
    });
    let refused = run(on, install).await.unwrap_err();
    assert!(refused.starts_with("license_not_accepted"), "{refused}");
    let downloads = run(on, ModelsCommand::Downloads { status: None })
        .await
        .unwrap();
    assert_eq!(downloads, "");
}
