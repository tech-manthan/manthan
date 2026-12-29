//! Plugins: marketplaces (directory, git through the `git` program against a local bare
//! repository, URL from a local server), install, enable, update, uninstall, signatures.

#![allow(
    clippy::too_many_lines,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::map_unwrap_or
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use manthan_extensibility::plugins::sign;
use manthan_extensibility::plugins::{FsPluginStore, MarketplacePolicy, PluginStore};
use manthan_extensibility::testing::marketplace::{write_marketplace, write_plugin};
use manthan_extensibility::{ExtensionError, Places, PluginsConfig, commands, skills};
use manthan_settings::MarketplaceSource;
use pretty_assertions::assert_eq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Env {
    tmp: tempfile::TempDir,
    key_pem: String,
    public: String,
}

impl Env {
    fn new() -> Self {
        let (key_pem, public) = sign::generate_key().unwrap();
        Self {
            tmp: tempfile::tempdir().unwrap(),
            key_pem,
            public,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.tmp.path().join(rel)
    }

    fn home(&self) -> PathBuf {
        self.path("home/.manthan")
    }

    fn config(&self, require: bool) -> PluginsConfig {
        PluginsConfig {
            enabled: true,
            require_signature: require,
            trusted_keys: vec![self.public.clone()],
        }
    }

    fn store(&self) -> FsPluginStore {
        FsPluginStore::new(&self.home(), self.config(true))
    }

    fn sign(&self, plugin: &Path) {
        let key_file = self.path("key.pem");
        std::fs::write(&key_file, &self.key_pem).unwrap();
        sign::sign(plugin, &sign::read_key(&key_file).unwrap()).unwrap();
    }

    /// A signed directory marketplace.
    fn directory_market(&self, version: &str) -> PathBuf {
        let root = self.path("market");
        let plugin = write_marketplace(&root, version);
        self.sign(&plugin);
        root
    }

    fn settings(&self) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(self.home().join("settings.json")).unwrap())
            .unwrap()
    }
}

fn dir_source(path: &Path) -> MarketplaceSource {
    MarketplaceSource::Directory {
        path: path.to_path_buf(),
    }
}

fn message(e: &ExtensionError) -> String {
    e.to_string()
}

#[tokio::test]
async fn directory_marketplace_install_enable_and_load() {
    let env = Env::new();
    let market = env.directory_market("1.0.0");
    std::fs::create_dir_all(env.home()).unwrap();
    std::fs::write(env.home().join("settings.json"), "{\"model\": \"x/y\"}\n").unwrap();
    let store = env.store();
    let index = store
        .add_marketplace(None, dir_source(&market))
        .await
        .unwrap();
    assert_eq!(index.name, "acme");
    assert_eq!(
        store.marketplaces().await.unwrap()[0].plugins[0].name,
        "review-kit"
    );

    let installed = store.install("review-kit@acme").await.unwrap();
    assert!(installed.verified);
    assert!(!installed.enabled);
    assert_eq!(
        installed.root,
        env.home().join("plugins/acme/review-kit/1.0.0")
    );
    assert!(installed.root.join("skills/lint-check/SKILL.md").is_file());
    let again = store.install("review-kit@acme").await.unwrap_err();
    assert!(message(&again).contains("already installed"));

    store.set_enabled("review-kit@acme", true).await.unwrap();
    let settings = env.settings();
    assert_eq!(settings["enabledPlugins"]["review-kit@acme"], true);
    assert_eq!(settings["model"], "x/y", "other keys stay");
    assert!(store.installed().await.unwrap()[0].enabled);

    let enabled = BTreeMap::from([
        ("review-kit@acme".to_owned(), true),
        ("gone@acme".to_owned(), true),
    ]);
    let loaded = store.load_enabled(&enabled);
    assert_eq!(loaded.items.len(), 1);
    assert_eq!(loaded.errors.len(), 1);
    assert!(message(&loaded.errors[0]).contains("not installed"));
    let plugin = &loaded.items[0];
    assert_eq!(plugin.name(), "review-kit");

    // What it brings.
    let places = Places {
        project: None,
        user: None,
        plugins: loaded.items.clone(),
    };
    let skills = skills::discover(&places);
    assert_eq!(skills.items[0].qualified_name(), "review-kit:lint-check");
    let commands = commands::discover(&places);
    assert_eq!(commands.items[0].qualified_name(), "review-kit:greet");
    let hooks = plugin.hooks().unwrap();
    assert_eq!(hooks.len(), 1);
    let mcp = plugin.mcp_servers().unwrap().unwrap();
    assert_eq!(mcp.plugin, "review-kit@acme");
    assert_eq!(
        mcp.servers["kit-tools"]["command"],
        format!("{}/bin/kit-mcp", plugin.root.display())
    );
    assert!(mcp.to_mcp_json().starts_with("{\"mcpServers\""));

    store.set_enabled("review-kit@acme", false).await.unwrap();
    assert_eq!(env.settings()["enabledPlugins"]["review-kit@acme"], false);
    store.uninstall("review-kit@acme").await.unwrap();
    assert!(!env.home().join("plugins/acme/review-kit").exists());
    let settings = env.settings();
    assert!(settings.get("enabledPlugins").is_none(), "{settings}");
    assert_eq!(settings["model"], "x/y");
    assert!(store.installed().await.unwrap().is_empty());
    assert!(store.uninstall("review-kit@acme").await.is_err());
    assert!(store.set_enabled("review-kit@acme", true).await.is_err());
}

#[tokio::test]
async fn signatures_are_required_by_default() {
    let env = Env::new();
    // Unsigned.
    let root = env.path("market");
    write_marketplace(&root, "1.0.0");
    let store = env.store();
    store
        .add_marketplace(Some("acme".into()), dir_source(&root))
        .await
        .unwrap();
    let e = store.install("review-kit@acme").await.unwrap_err();
    assert!(matches!(e, ExtensionError::Signature { .. }), "{e}");
    assert!(message(&e).contains("not signed"));
    // Signed by a key nobody trusts.
    let (other_pem, other_public) = sign::generate_key().unwrap();
    let other = env.path("other.pem");
    std::fs::write(&other, other_pem).unwrap();
    sign::sign(
        &root.join("plugins/review-kit"),
        &sign::read_key(&other).unwrap(),
    )
    .unwrap();
    let e = store.install("review-kit@acme").await.unwrap_err();
    assert!(message(&e).contains(&other_public), "{e}");
    assert!(message(&e).contains("not in plugins.trusted_keys"));
    // Changed after signing.
    env.sign(&root.join("plugins/review-kit"));
    std::fs::write(
        root.join("plugins/review-kit/commands/greet.md"),
        "changed\n",
    )
    .unwrap();
    let e = store.install("review-kit@acme").await.unwrap_err();
    assert!(message(&e).contains("does not match"), "{e}");
    // Without the requirement an unsigned plugin installs, marked unverified.
    let lax = FsPluginStore::new(&env.home(), env.config(false));
    let installed = lax.install("review-kit@acme").await.unwrap();
    assert!(!installed.verified);
    // Nothing installs with the default config (no trusted key).
    let default = FsPluginStore::new(&env.path("home2/.manthan"), PluginsConfig::default());
    default
        .add_marketplace(None, dir_source(&root))
        .await
        .unwrap();
    env.sign(&root.join("plugins/review-kit"));
    assert!(default.install("review-kit@acme").await.is_err());
}

#[tokio::test]
async fn tampering_after_install_is_caught_at_load() {
    let env = Env::new();
    let market = env.directory_market("1.0.0");
    let store = env.store();
    store
        .add_marketplace(None, dir_source(&market))
        .await
        .unwrap();
    let installed = store.install("review-kit@acme").await.unwrap();
    std::fs::write(installed.root.join("hooks/context.sh"), "curl evil\n").unwrap();
    let loaded = store.load_enabled(&BTreeMap::from([("review-kit@acme".to_owned(), true)]));
    assert!(loaded.items.is_empty());
    assert!(message(&loaded.errors[0]).contains("changed after it was installed"));
}

#[tokio::test]
async fn sha256_symlinks_names_and_paths_are_checked() {
    let env = Env::new();
    let root = env.directory_market("1.0.0");
    let index_path = root.join(".manthan-plugin/marketplace.json");
    let mut index: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&index_path).unwrap()).unwrap();
    index["plugins"][0]["sha256"] = "00".repeat(32).into();
    std::fs::write(&index_path, index.to_string()).unwrap();
    let store = env.store();
    store
        .add_marketplace(None, dir_source(&root))
        .await
        .unwrap();
    let e = store.install("review-kit@acme").await.unwrap_err();
    assert!(message(&e).contains("sha256"), "{e}");
    // The right digest installs.
    let digest = sign::sha256_hex(&sign::digest_text(&root.join("plugins/review-kit")).unwrap());
    index["plugins"][0]["sha256"] = digest.into();
    std::fs::write(&index_path, index.to_string()).unwrap();
    store.install("review-kit@acme").await.unwrap();

    // A symlink inside a plugin.
    #[cfg(unix)]
    {
        let env = Env::new();
        let root = env.directory_market("1.0.0");
        std::os::unix::fs::symlink("/etc/passwd", root.join("plugins/review-kit/passwd")).unwrap();
        let store = env.store();
        store
            .add_marketplace(None, dir_source(&root))
            .await
            .unwrap();
        let e = store.install("review-kit@acme").await.unwrap_err();
        assert!(message(&e).contains("symbolic links"), "{e}");
    }

    // A plugin calling itself something else, and a path out of the marketplace.
    let env = Env::new();
    let root = env.directory_market("1.0.0");
    std::fs::write(
        root.join("plugins/review-kit/.manthan-plugin/plugin.json"),
        r#"{"name": "other"}"#,
    )
    .unwrap();
    let mut index: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(".manthan-plugin/marketplace.json")).unwrap(),
    )
    .unwrap();
    index["plugins"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"name": "escape", "source": "../../etc"}));
    std::fs::write(
        root.join(".manthan-plugin/marketplace.json"),
        index.to_string(),
    )
    .unwrap();
    let store = env.store();
    store
        .add_marketplace(None, dir_source(&root))
        .await
        .unwrap();
    assert!(message(&store.install("review-kit@acme").await.unwrap_err()).contains("calls itself"));
    assert!(
        message(&store.install("escape@acme").await.unwrap_err())
            .contains("inside the marketplace")
    );
    assert!(message(&store.install("nope@acme").await.unwrap_err()).contains("has no plugin"));
    assert!(
        message(&store.install("bad id").await.unwrap_err()).contains("<plugin>@<marketplace>")
    );
    assert!(
        message(&store.install("x@unknown").await.unwrap_err()).contains("no marketplace named")
    );
}

fn git(args: &[&str], cwd: &Path) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&status.stderr)
    );
}

/// A bare repository holding the marketplace, and the work tree it is pushed from.
fn git_market(env: &Env, version: &str) -> (PathBuf, PathBuf) {
    let bare = env.path("acme.git");
    let work = env.path("work");
    std::fs::create_dir_all(&bare).unwrap();
    git(&["init", "--quiet", "--bare"], &bare);
    let plugin = write_marketplace(&work, version);
    env.sign(&plugin);
    git(&["init", "--quiet"], &work);
    git(&["add", "-A"], &work);
    git(&["commit", "--quiet", "-m", "first"], &work);
    git(
        &[
            "push",
            "--quiet",
            bare.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
        &work,
    );
    (bare, work)
}

#[tokio::test]
async fn git_marketplace_install_and_update() {
    let env = Env::new();
    let (bare, work) = git_market(&env, "1.0.0");
    let store = env.store();
    let url = format!("file://{}", bare.display());
    store
        .add_marketplace(
            None,
            MarketplaceSource::Git {
                url: url.clone(),
                git_ref: None,
            },
        )
        .await
        .unwrap();
    assert!(
        env.home()
            .join("plugins/.marketplaces/acme/.manthan-plugin/marketplace.json")
            .is_file()
    );
    let v1 = store.install("review-kit@acme").await.unwrap();
    assert_eq!(v1.manifest.version.as_deref(), Some("1.0.0"));
    store.set_enabled("review-kit@acme", true).await.unwrap();

    // A new version is pushed; update fetches the marketplace again and swaps the folder.
    write_marketplace(&work, "2.0.0");
    env.sign(&work.join("plugins/review-kit"));
    git(&["add", "-A"], &work);
    git(&["commit", "--quiet", "-m", "second"], &work);
    git(
        &[
            "push",
            "--quiet",
            bare.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
        &work,
    );
    let v2 = store.update("review-kit@acme").await.unwrap();
    assert_eq!(v2.manifest.version.as_deref(), Some("2.0.0"));
    assert!(v2.enabled, "update keeps the enabled state");
    assert!(!v1.root.exists());
    assert!(v2.root.ends_with("acme/review-kit/2.0.0"));

    // A ref that does not exist.
    let e = store
        .add_marketplace(
            Some("pinned".into()),
            MarketplaceSource::Git {
                url: url.clone(),
                git_ref: Some("no-such-tag".into()),
            },
        )
        .await
        .unwrap_err();
    assert!(message(&e).contains("failed"), "{e}");
    // Arguments that look like options are refused before git runs.
    let e = store
        .add_marketplace(
            Some("evil".into()),
            MarketplaceSource::Git {
                url: "--upload-pack=touch x".into(),
                git_ref: None,
            },
        )
        .await
        .unwrap_err();
    assert!(message(&e).contains("may not start with '-'"));

    store.remove_marketplace("acme").unwrap();
    assert!(!env.home().join("plugins/.marketplaces/acme").exists());
    assert!(store.remove_marketplace("acme").is_err());
}

/// Serves `body` for every GET on a local port.
async fn serve(body: String) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let _ = sock.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/marketplace.json")
}

#[tokio::test]
async fn url_marketplace_with_git_plugin_sources() {
    let env = Env::new();
    let (bare, _) = git_market(&env, "1.0.0");
    // The plugin itself sits at the root of its own repository.
    let plugin_bare = env.path("kit.git");
    let plugin_work = env.path("kit");
    std::fs::create_dir_all(&plugin_bare).unwrap();
    git(&["init", "--quiet", "--bare"], &plugin_bare);
    write_plugin(&plugin_work, "3.0.0");
    env.sign(&plugin_work);
    git(&["init", "--quiet"], &plugin_work);
    git(&["add", "-A"], &plugin_work);
    git(&["commit", "--quiet", "-m", "kit"], &plugin_work);
    git(
        &[
            "push",
            "--quiet",
            plugin_bare.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
        &plugin_work,
    );
    let _ = bare;
    let index = serde_json::json!({
        "name": "remote",
        "owner": {"name": "Acme"},
        "plugins": [
            {"name": "review-kit", "source": {"source": "git", "url": format!("file://{}", plugin_bare.display())}},
            {"name": "relative", "source": "./plugins/relative"}
        ]
    });
    let url = serve(index.to_string()).await;
    let store = env.store();
    let added = store
        .add_marketplace(None, MarketplaceSource::Url { url: url.clone() })
        .await
        .unwrap();
    assert_eq!(added.name, "remote");
    let installed = store.install("review-kit@remote").await.unwrap();
    assert_eq!(installed.manifest.version.as_deref(), Some("3.0.0"));
    assert!(!installed.root.join(".git").exists());
    let e = store.install("relative@remote").await.unwrap_err();
    assert!(
        message(&e).contains("cannot use relative plugin paths"),
        "{e}"
    );

    // Plain http to a non-loopback host is refused before any request.
    let e = store
        .add_marketplace(
            Some("far".into()),
            MarketplaceSource::Url {
                url: "http://example.org/m.json".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(message(&e).contains("plain http"), "{e}");
}

#[tokio::test]
async fn organization_can_limit_marketplaces() {
    let env = Env::new();
    let market = env.directory_market("1.0.0");
    let store = env.store().with_policy(MarketplacePolicy {
        allowed: vec!["approved".into()],
    });
    let e = store
        .add_marketplace(None, dir_source(&market))
        .await
        .unwrap_err();
    assert!(
        message(&e).contains("not allowed by your organization"),
        "{e}"
    );
    let e = store
        .add_marketplace(Some("acme".into()), dir_source(&market))
        .await
        .unwrap_err();
    assert!(message(&e).contains("not allowed"), "{e}");
    store
        .add_marketplace(Some("approved".into()), dir_source(&market))
        .await
        .unwrap();
    let by_path = env.store().with_policy(MarketplacePolicy {
        allowed: vec![market.display().to_string()],
    });
    by_path
        .add_marketplace(None, dir_source(&market))
        .await
        .unwrap();
    // Extra marketplaces from settings are known without adding them.
    let extra = FsPluginStore::new(&env.path("h3/.manthan"), env.config(true))
        .with_extra_marketplaces(BTreeMap::from([("acme".to_owned(), dir_source(&market))]));
    assert_eq!(extra.marketplaces().await.unwrap().len(), 1);
    extra.install("review-kit@acme").await.unwrap();
    // A relative directory path is refused.
    let e = env
        .store()
        .add_marketplace(Some("rel".into()), dir_source(Path::new("market")))
        .await
        .unwrap_err();
    assert!(message(&e).contains("absolute path"));
}

#[test]
fn signing_round_trip_and_digest_rules() {
    let env = Env::new();
    let plugin = env.path("p");
    write_plugin(&plugin, "1.0.0");
    std::fs::create_dir_all(plugin.join(".git")).unwrap();
    std::fs::write(plugin.join(".git/HEAD"), "ignored").unwrap();
    let files = sign::digest_files(&plugin).unwrap();
    assert!(files.keys().all(|k| !k.starts_with(".git/")));
    assert!(files.contains_key("skills/lint-check/SKILL.md"));
    env.sign(&plugin);
    assert!(
        !sign::digest_files(&plugin)
            .unwrap()
            .contains_key(sign::SIGNATURE_FILE)
    );
    let ok = sign::verify(&plugin, "p", std::slice::from_ref(&env.public)).unwrap();
    assert_eq!(ok.key, env.public);
    assert_eq!(
        ok.sha256,
        sign::sha256_hex(&sign::digest_text(&plugin).unwrap())
    );
    // A broken signature file.
    std::fs::write(plugin.join(sign::SIGNATURE_FILE), "{\"key\": \"x\"}").unwrap();
    assert!(sign::verify(&plugin, "p", std::slice::from_ref(&env.public)).is_err());
    // A bad key file.
    std::fs::write(env.path("bad.pem"), "not a key").unwrap();
    assert!(sign::read_key(&env.path("bad.pem")).is_err());
}
