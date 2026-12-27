//! The loader end to end: layers, strictness, secrets, validation, `config show`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use manthan_config::duration::parse_duration;
use manthan_config::{
    BindAddr, CliOverrides, ConfigErrors, ExposureProvider, LoadOptions, Loaded, LogFormat, Secret,
    Source, load,
};
use pretty_assertions::assert_eq;
use serde_json::json;
use tempfile::TempDir;

struct Setup {
    dir: TempDir,
    options: LoadOptions,
}

impl Setup {
    fn new(toml: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manthan.toml");
        std::fs::write(&path, toml).unwrap();
        let options = LoadOptions {
            path: Some(path),
            ..LoadOptions::default()
        };
        Self { dir, options }
    }

    fn env(mut self, name: &str, value: &str) -> Self {
        self.options.env.insert(name.into(), value.into());
        self
    }

    fn file(&self, name: &str, text: &str) -> String {
        let path = self.dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    }

    fn load(&self) -> Result<Loaded, ConfigErrors> {
        load(&self.options)
    }

    /// Every `(key, message)` of a load that must fail.
    fn errors(&self) -> Vec<(String, String)> {
        let errors = self.load().expect_err("must be rejected").0;
        errors.into_iter().map(|p| (p.key, p.message)).collect()
    }

    fn rejects(&self, key: &str) {
        let errors = self.errors();
        assert!(errors.iter().any(|(k, _)| k == key), "{key}: {errors:?}");
    }
}

#[test]
fn no_file_and_no_env_gives_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let options = LoadOptions {
        path: Some(dir.path().join("absent.toml")),
        ..LoadOptions::default()
    };
    let loaded = load(&options).unwrap();
    assert_eq!(loaded.config, manthan_config::Config::default());
    assert_eq!(loaded.source("server.bind"), Source::Default);
}

#[test]
fn later_layers_win() {
    let mut s = Setup::new(
        "[server]\nbind = \"127.0.0.1:1001\"\nmax_connections = 7\nhttp2 = false\n\
         [telemetry]\nlog_format = \"json\"\n",
    )
    .env("MANTHAN_SERVER__BIND", "127.0.0.1:1002")
    .env("MANTHAN_SERVER__MAX_CONNECTIONS", "9")
    .env("MANTHAN_AUTH__DEVICE_FLOW__CLIENT_IDS", "[\"a\", \"b\"]")
    .env("MANTHAN_FLAG_AUTH__SIGNUP__MODE", "open")
    .env("MANTHAN_CONFIG", "/elsewhere.toml")
    // Reserved for tools: neither a key nor an error.
    .env("MANTHAN_DOCTOR_API_KEY", "mk_live_x")
    .env("MANTHAN_CLI_ANYTHING", "x")
    // Read by the client libraries: neither a key nor an error.
    .env("MANTHAN_BASE_URL", "https://example.test/v1")
    .env("MANTHAN_API_KEY", "mk_live_x")
    .env("MANTHAN_URL", "https://example.test")
    .env("UNRELATED", "x");
    s.options.cli = CliOverrides {
        bind: Some("127.0.0.1:1003".into()),
        ..CliOverrides::default()
    };
    let l = s.load().unwrap();
    let file = s.options.path.clone().unwrap();
    assert_eq!(
        l.config.server.bind,
        BindAddr::Tcp(([127, 0, 0, 1], 1003).into())
    );
    assert_eq!(l.config.server.max_connections, 9);
    assert!(!l.config.server.http2);
    assert_eq!(l.config.auth.device_flow.client_ids, ["a", "b"]);
    assert_eq!(l.config.telemetry.log_format, LogFormat::Json);
    assert_eq!(l.source("server.bind"), Source::Cli("--bind"));
    assert_eq!(
        l.source("server.max_connections"),
        Source::Env("MANTHAN_SERVER__MAX_CONNECTIONS".into())
    );
    assert_eq!(l.source("server.http2"), Source::File(file, 4));
}

#[test]
fn config_path_comes_from_cli_then_env_then_the_working_directory() {
    let mut o = LoadOptions::default();
    assert_eq!(o.file(), PathBuf::from("manthan.toml"));
    o.env = BTreeMap::from([("MANTHAN_CONFIG".into(), "/e.toml".into())]);
    assert_eq!(o.file(), PathBuf::from("/e.toml"));
    o.path = Some("/c.toml".into());
    assert_eq!(o.file(), PathBuf::from("/c.toml"));
}

#[test]
fn all_problems_are_reported_with_key_and_source() {
    let s = Setup::new(
        "[server]\nbnd = \"x\"\nmax_connections = \"many\"\npublic_url = \"https://a.example\"\n\
         shutdown_grace = \"5\"\n[backends.llama_server]\nhost = \"0.0.0.0\"\n[nope]\na = 1\n",
    )
    .env("MANTHAN_DATABASE__MAX_CONNECTIONS", "lots")
    .env("MANTHAN_SERVR__BIND", "x")
    .env("MANTHAN_MODELS", "[]");
    let errors = s.load().unwrap_err();
    let mut keys: Vec<&str> = errors.0.iter().map(|p| p.key.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "backends.llama_server.host",
            "database.max_connections",
            "models",
            "nope.a",
            "server.bnd",
            "server.max_connections",
            "server.public_url",
            "server.shutdown_grace",
            "servr.bind",
        ]
    );
    let text = errors.to_string();
    assert!(
        text.contains("manthan.toml:2): unknown field `bnd`"),
        "{text}"
    );
    assert!(text.contains("MANTHAN_SERVR__BIND"), "{text}");
    assert!(text.contains("manthan.toml:7"), "{text}");
}

#[test]
fn unreadable_or_broken_file_is_an_error() {
    let s = Setup::new("[server\n");
    let e = s.load().unwrap_err();
    assert!(e.to_string().contains("manthan.toml:1"), "{e}");
    let mut dir = Setup::new("");
    dir.options.path = Some(dir.dir.path().to_owned());
    assert!(dir.load().unwrap_err().to_string().contains("cannot read"));
}

/// Threat: T-DATA-03
#[test]
fn config_rejects_secret_in_toml() {
    for (table, name) in [
        ("auth.turnstile", "secret"),
        ("email.smtp", "password"),
        ("telemetry.metrics", "token"),
    ] {
        let e = Setup::new(&format!("[{table}]\n{name} = \"hunter2\"\n"))
            .load()
            .unwrap_err();
        let key = format!("{table}.{name}");
        assert_eq!(e.0[0].key, key);
        assert_eq!(
            e.0[0].message,
            format!("secret `{key}` must come from env or a file")
        );
        assert!(!format!("{e} {e:?}").contains("hunter2"));

        // The same secret given to the section instead of the key.
        let (parent, section) = table.split_once('.').unwrap();
        let e = Setup::new(&format!("[{parent}]\n{section} = \"hunter2\"\n"))
            .load()
            .unwrap_err();
        assert_eq!(e.0[0].key, table);
        assert!(!format!("{e} {e:?}").contains("hunter2"));
    }
}

/// Threat: T-DATA-03. A section that is given a text value, and other values of the wrong type.
#[test]
fn no_error_repeats_a_value() {
    let url = "postgres://u:hunter2@db.example/m";
    let mut cases = Vec::new();
    for (name, value) in [
        ("DATABASE", url),
        ("DATABASE__URL", "hunter2"),
        ("DATABASE__MAX_CONNECTIONS", url),
        ("AUTH", "hunter2"),
        ("AUTH__TURNSTILE", "hunter2"),
        ("EMAIL", "[\"hunter2\"]"),
        ("EMAIL__SMTP", "smtp://u:hunter2@mail.example"),
        ("EMAIL__SMTP__TIMEOUT", "hunter2"),
        ("EMAIL__SMTP__TLS", "hunter2, expected `hunter2`"),
        ("TELEMETRY__METRICS", "hunter2"),
        ("TELEMETRY__METRICS__BIND", "hunter2"),
        ("SERVER__BIND", "hunter2"),
        ("SERVER__TRUSTED_PROXIES", "[\"hunter2\"]"),
        ("EXPOSURE__PUBLIC_URL", "https://u:hunter2@a.example"),
    ] {
        let key = name.to_lowercase().replace("__", ".");
        let setup = Setup::new("").env(&format!("MANTHAN_{name}"), value);
        cases.push((key, setup));
    }
    for (key, toml) in [
        ("database", format!("database = \"{url}\"")),
        ("database.url", format!("[database]\nurl = [\"{url}\"]")),
        ("email.smtp", "[email]\nsmtp = \"hunter2\"".to_owned()),
        (
            "auth.turnstile",
            "[auth]\nturnstile = [\"hunter2\"]".to_owned(),
        ),
        (
            "backends.llama_server.env_passthrough",
            "[backends.llama_server]\nenv_passthrough = [\"A=hunter2\"]".to_owned(),
        ),
    ] {
        cases.push((key.to_owned(), Setup::new(&toml)));
    }
    for field in [
        "url = \"//u:hunter2@llm.example\"",
        "url = \"http://u:hunter2@[bad\"",
        "url = \"http://u:hunter2@llm.example/v1\"",
        "url = [\"http://u:hunter2@llm.example\"]",
        "extra_args = \"--api-key hunter2\"",
        "api_key_env = \"sk-hunter2\"",
        "idle_unload = \"hunter2\"",
        "load_mode = \"hunter2\"",
    ] {
        let name = field.split(' ').next().unwrap();
        let toml = format!("[[models]]\nname = \"m\"\nbackend = \"openai_compat\"\n{field}");
        cases.push((format!("models[0].{name}"), Setup::new(&toml)));
    }
    for (key, setup) in cases {
        let e = setup.load().expect_err(&key);
        assert!(e.0.iter().any(|p| p.key == key), "{key}: {e}");
        assert!(!format!("{e} {e:?}").contains("hunter2"), "{key}: {e}");
    }
}

#[test]
fn errors_say_what_is_expected() {
    let s = Setup::new(
        "database = \"x\"\n[server]\nshutdown_grace = \"5\"\nmax_connections = \"many\"\n\
         bind = \"here\"\n[email.smtp]\ntls = \"yes\"\n",
    );
    let errors = s.errors();
    let of = |key: &str| &errors.iter().find(|(k, _)| k == key).unwrap().1;
    assert_eq!(of("database"), "is a section, not a value");
    assert_eq!(of("server.max_connections"), "expected u32");
    assert!(of("server.shutdown_grace").contains("1h30m"));
    assert!(of("server.bind").contains("unix:<path>"));
    assert!(of("email.smtp.tls").starts_with("expected one of `"));
}

/// Threat: T-DATA-03
#[test]
fn config_rejects_db_url_with_password_in_toml() {
    for url in [
        "postgres://u:hunter2@db.example/m",
        "postgres://u@db.example/m?password=hunter2",
        "postgres://u:hunter2@[bad/m",
    ] {
        let toml = format!("[database]\nurl = \"{url}\"\n");
        let e = Setup::new(&toml).load().unwrap_err();
        assert_eq!(e.0[0].key, "database.url");
        assert!(!format!("{e} {e:?}").contains("hunter2"));
    }
    let ok = Setup::new("[database]\nurl = \"postgres://db.example/m\"\n");
    assert!(ok.load().is_ok());
    let env = Setup::new("").env("MANTHAN_DATABASE__URL", "postgres://u:p@db.example/m");
    assert_eq!(
        env.load().unwrap().config.database.url.expose(),
        "postgres://u:p@db.example/m"
    );
}

#[test]
fn secret_files_are_read_and_trimmed() {
    let s = Setup::new("");
    let password = s.file("smtp", "pa ss \r\n");
    let token = s.file("token", "tok\n");
    let proxy = s.file("proxy", "shared\n");
    let url = s.file("url", "sqlite://x.db\n");
    let s = s
        .env("MANTHAN_EMAIL__SMTP__PASSWORD_FILE", &password)
        .env("MANTHAN_TELEMETRY__METRICS__TOKEN_FILE", &token)
        .env("MANTHAN_SERVER__PROXY_SECRET_FILE", &proxy)
        .env("MANTHAN_DATABASE__URL", "sqlite://loses.db")
        .env("MANTHAN_DATABASE__URL_FILE", &url);
    let l = s.load().unwrap();
    let smtp = &l.config.email.smtp;
    assert_eq!(smtp.password, Some(Secret::new("pa ss ".into())));
    assert_eq!(
        l.config.telemetry.metrics.token,
        Some(Secret::new("tok".into()))
    );
    assert_eq!(l.proxy_secret, Some(Secret::new("shared".into())));
    assert_eq!(l.config.database.url.expose(), "sqlite://x.db");
    assert_eq!(l.source("database.url"), Source::SecretFile(url.into()));

    let empty = Setup::new("");
    let path = empty.file("empty", "\n");
    empty
        .env("MANTHAN_AUTH__TURNSTILE__SECRET_FILE", &path)
        .rejects("auth.turnstile.secret_file");
    Setup::new("")
        .env("MANTHAN_AUTH__TURNSTILE__SECRET_FILE", "/does/not/exist")
        .rejects("auth.turnstile.secret_file");
}

#[test]
fn env_text_stays_text_where_text_is_wanted() {
    let l = Setup::new("")
        .env("MANTHAN_EMAIL__SMTP__PASSWORD", "1234")
        .env("MANTHAN_AUTH__JWT__AUDIENCE", "true")
        .env("MANTHAN_AUTH__JWT__KEY_FILE", "")
        .load()
        .unwrap();
    let password = l.config.email.smtp.password.clone().unwrap();
    assert_eq!(password.expose(), "1234");
    assert_eq!(l.config.auth.jwt.audience, "true");
    assert_eq!(l.config.auth.jwt.key_file, None);
    assert_eq!(
        l.config.jwt_key_file(),
        PathBuf::from("data/jwt-ed25519.pem")
    );
}

/// Threat: T-DATA-03
#[test]
fn config_show_redacts_secrets() {
    let s =
        Setup::new("[server]\nmax_connections = 3\n[[models]]\nname = \"m\"\nbackend = \"mock\"\n")
            .env("MANTHAN_DATABASE__URL", "postgres://u:hunter2@db.example/m")
            .env("MANTHAN_EMAIL__SMTP__PASSWORD", "hunter2")
            .env("MANTHAN_AUTH__TURNSTILE__SECRET", "hunter2")
            .env("MANTHAN_TELEMETRY__METRICS__TOKEN", "hunter2");
    let l = s.load().unwrap();
    let shown = l.show();
    assert!(!format!("{shown:?} {l:?}").contains("hunter2"));
    let get = |key: &str| {
        let found = shown.iter().find(|e| e.key == key);
        found.unwrap_or_else(|| panic!("{key} is not shown"))
    };
    for key in [
        "database.url",
        "email.smtp.password",
        "auth.turnstile.secret",
        "telemetry.metrics.token",
    ] {
        assert!(get(key).is_redacted(), "{key}");
        assert!(matches!(get(key).source, Source::Env(_)), "{key}");
    }
    assert_eq!(get("server.max_connections").value, json!(3));
    assert!(
        get("server.max_connections")
            .source
            .to_string()
            .ends_with(":2")
    );
    assert!(get("models[0].name").source.to_string().ends_with(":4"));
    assert_eq!(get("server.http2").source, Source::Default);

    let plain = Setup::new("").load().unwrap().show();
    let url = plain.iter().find(|e| e.key == "database.url").unwrap();
    assert!(
        !url.is_redacted(),
        "a URL without a password is not a secret"
    );
}

/// Threat: T-DATA-03
#[test]
fn secret_debug_impl_is_redacted() {
    let s = Secret::new("hunter2".to_owned());
    assert!(!format!("{s:?} {s} {:?}", Some(&s)).contains("hunter2"));
}

/// Threat: T-NET-02
#[test]
fn config_rejects_non_loopback_bind_with_tunnel_provider() {
    for provider in ["tailscale-funnel", "cloudflare-tunnel"] {
        for (bind, ok) in [
            ("0.0.0.0:8080", false),
            ("[::]:8080", false),
            ("127.0.0.1:8080", true),
            ("[::1]:8080", true),
        ] {
            let s = Setup::new(&format!(
                "[server]\nbind = \"{bind}\"\n[exposure]\nprovider = \"{provider}\"\n\
                 public_url = \"https://a.example\"\n"
            ));
            let secret = s.file("proxy", "shared");
            let s = s.env("MANTHAN_SERVER__PROXY_SECRET_FILE", &secret);
            if ok {
                s.load().unwrap();
            } else {
                s.rejects("server.bind");
            }
        }
    }
}

/// Threat: T-LOCAL-03. Without Unix sockets (Windows) only the proxy secret is left.
#[test]
fn config_requires_unix_socket_or_proxy_secret_with_exposure() {
    for provider in ["tailscale-funnel", "cloudflare-tunnel", "reverse-proxy"] {
        let exposure =
            format!("[exposure]\nprovider = \"{provider}\"\npublic_url = \"https://a.example\"\n");
        Setup::new(&exposure).rejects("exposure.provider");
        let unix = Setup::new(&format!("{exposure}[server]\nbind = \"unix:run/m.sock\"\n"));
        if cfg!(unix) {
            assert_ne!(
                unix.load().unwrap().config.exposure.provider,
                ExposureProvider::None
            );
        } else {
            unix.rejects("server.bind");
        }
        let secret = Setup::new(&exposure);
        let path = secret.file("proxy", "shared");
        let secret = secret.env("MANTHAN_SERVER__PROXY_SECRET_FILE", &path);
        assert!(secret.load().unwrap().proxy_secret.is_some());
    }
}

/// Threat: T-SIDE-01
#[test]
fn config_rejects_non_loopback_llama_host() {
    for host in ["0.0.0.0", "::", "192.168.1.5"] {
        Setup::new(&format!("[backends.llama_server]\nhost = \"{host}\"\n"))
            .rejects("backends.llama_server.host");
    }
}

/// Threat: T-EXPO-01
#[test]
fn config_rejects_non_loopback_metrics_bind_without_token() {
    let s = Setup::new("[telemetry.metrics]\nbind = \"0.0.0.0:9464\"\n");
    s.rejects("telemetry.metrics.bind");
    let s = s.env("MANTHAN_TELEMETRY__METRICS__TOKEN", "t");
    s.load().unwrap();
    Setup::new("[telemetry.metrics]\nbind = \"\"\n")
        .load()
        .unwrap();
}

#[test]
fn values_outside_the_rules_are_rejected() {
    for (toml, key) in [
        (
            "[auth.password]\nargon2_m_kib = 19455",
            "auth.password.argon2_m_kib",
        ),
        ("[auth.password]\nargon2_t = 0", "auth.password.argon2_t"),
        (
            "[auth.jwt]\nkey_file = \"/no/such/key\"",
            "auth.jwt.key_file",
        ),
        ("[database]\nurl = \"mysql://h/d\"", "database.url"),
        (
            "[database]\nmax_connections = 0",
            "database.max_connections",
        ),
        (
            "[server]\nheader_read_timeout = \"0s\"",
            "server.header_read_timeout",
        ),
        (
            "[exposure]\npublic_url = \"http://a.example\"",
            "exposure.public_url",
        ),
        (
            "[exposure]\nextra_origins = [\"*\"]",
            "exposure.extra_origins",
        ),
        ("[email]\nmailer = \"smtp\"", "email.from"),
        (
            "[email.smtp]\nhost = \"mx.example\"\ntls = \"none\"",
            "email.smtp.tls",
        ),
        (
            "[telemetry.otlp]\nendpoint = \"x\"",
            "telemetry.otlp.endpoint",
        ),
        (
            "[backends.llama_server]\nport_range = \"9-8\"",
            "backends.llama_server.port_range",
        ),
        (
            "[backends.llama_server]\nenv_passthrough = [\"LLAMA_ARG_HOST\"]",
            "backends.llama_server.env_passthrough",
        ),
        (
            "[backends.llama_server]\nenv_passthrough = [\"MANTHAN_X\"]",
            "backends.llama_server.env_passthrough",
        ),
    ] {
        Setup::new(toml).rejects(key);
    }
    for path in [
        "/",
        "ui",
        "/ui/",
        "/v1",
        "/v1/x",
        "/auth",
        "/admin/ui",
        "/a/../b",
        "/metrics",
    ] {
        Setup::new(&format!("[ui]\nbase_path = \"{path}\"")).rejects("ui.base_path");
    }
    for path in ["/ui", "/v1x", "/a/b"] {
        let s = Setup::new(&format!("[ui]\nbase_path = \"{path}\""));
        s.load().unwrap();
    }
}

#[test]
fn email_sender_branding_and_retry_are_validated() {
    for (toml, key) in [
        ("[email]\nfrom = \"no address\"", "email.from"),
        ("[email]\nfrom = \"Manthan <a@b>\"", "email.from"),
        (
            "[email]\nfrom = \"Ma<nthan <a@example.test>\"",
            "email.from",
        ),
        ("[email]\nreply_to = \"help\"", "email.reply_to"),
        ("[email]\nproduct_name = \"\"", "email.product_name"),
        ("[email]\naccent = \"orange\"", "email.accent"),
        ("[email]\naccent = \"#FF5B1\"", "email.accent"),
        ("[email]\nsend_timeout = \"0s\"", "email.send_timeout"),
        ("[email.retry]\nattempts = 0", "email.retry.attempts"),
        ("[email.retry]\nattempts = 11", "email.retry.attempts"),
        (
            "[email.retry]\ninitial_backoff = \"10s\"\nmax_backoff = \"5s\"",
            "email.retry.max_backoff",
        ),
    ] {
        Setup::new(toml).rejects(key);
    }
    let good = "[email]\nfrom = \"Manthan <no-reply@example.test>\"\n\
                reply_to = \"help@example.test\"\nproduct_name = \"Acme AI\"\n\
                accent = \"#0a7cff\"\n[email.retry]\nattempts = 1\n";
    let loaded = Setup::new(good).load().unwrap();
    assert_eq!(loaded.config.email.product_name, "Acme AI");
    assert_eq!(
        manthan_config::mailbox_address("Manthan <no-reply@example.test>"),
        Some("no-reply@example.test")
    );
}

#[test]
fn models_are_validated_field_by_field() {
    let llama = "[[models]]\nname = \"m\"\nbackend = \"llama_server\"\npath = \"m.gguf\"\n";
    Setup::new(llama).load().unwrap();
    for (extra, field) in [
        ("nope = 1", "nope"),
        ("ctx_size = \"big\"", "ctx_size"),
        ("ctx_size = 0", "ctx_size"),
        ("parallel = 9000", "parallel"),
        (
            "capabilities = [\"embeddings\", \"chat\"]\npooling = \"last\"",
            "capabilities",
        ),
        ("capabilities = [\"embeddings\"]", "pooling"),
        ("capabilities = [\"fly\"]", "capabilities"),
        ("pooling = \"last\"", "pooling"),
        ("sha256 = \"abc\"", "sha256"),
        ("mmproj_path = \"../x.gguf\"", "mmproj_path"),
        ("mmproj_path = \"/x.gguf\"", "mmproj_path"),
        ("aliases = [\"m\"]", "aliases"),
        ("aliases = [\"Bad Name\"]", "aliases"),
        ("api_key_env = \"KEY\"", "api_key_env"),
        ("idle_unload = \"soon\"", "idle_unload"),
        ("capabilities = [\"rerank\", \"chat\"]", "capabilities"),
        ("capabilities = [\"rerank\"]\npooling = \"last\"", "pooling"),
        (
            "capabilities = [\"transcription\", \"chat\"]",
            "capabilities",
        ),
    ] {
        Setup::new(&format!("{llama}{extra}\n")).rejects(&format!("models[0].{field}"));
    }
    for extra in [
        "capabilities = [\"rerank\"]",
        "capabilities = [\"rerank\"]\npooling = \"rank\"",
        "capabilities = [\"transcription\"]",
    ] {
        Setup::new(&format!("{llama}{extra}\n")).load().unwrap();
    }
    Setup::new("[files]\nstore = \"s3\"\n").rejects("files.s3.bucket");
    let s3 = "[files]\nstore = \"s3\"\n[files.s3]\nbucket = \"uploads\"\n";
    Setup::new(s3).load().unwrap();
    Setup::new(&format!("{s3}endpoint = \"http://files.example\"\n")).rejects("files.s3.endpoint");
    Setup::new(&format!("{s3}endpoint = \"https://s3.example/sub\"\n"))
        .rejects("files.s3.endpoint");
    Setup::new(&format!("{s3}endpoint = \"http://127.0.0.1:9000\"\n"))
        .load()
        .unwrap();
    Setup::new(&format!("{s3}secret_access_key = \"x\"\n")).rejects("files.s3.secret_access_key");
    let files = Setup::new("[files]\ndir = \"uploads\"\n").load().unwrap();
    assert_eq!(files.config.files.dir, std::path::PathBuf::from("uploads"));
    Setup::new("[images]\nfetch_timeout = \"0s\"\n").rejects("images.fetch_timeout");
    let images = Setup::new("[images]\nfetch_allowed_networks = [\"192.168.1.0/24\"]\n")
        .load()
        .unwrap();
    assert_eq!(images.config.images.fetch_allowed_networks.len(), 1);
    assert_eq!(images.config.images.fetch_max_redirects, 3);
    Setup::new("[[models]]\nname = \"m\"\n").rejects("models[0].backend");
    Setup::new("[[models]]\nname = \"m\"\nbackend = \"llama_server\"\n").rejects("models[0].path");
    let remote = "[[models]]\nname = \"m\"\nbackend = \"openai_compat\"\n";
    Setup::new(remote).rejects("models[0].url");
    Setup::new(&format!("{remote}url = \"https://u:p@a.example/v1\"\n")).rejects("models[0].url");
    Setup::new(&format!("{llama}{llama}")).rejects("models[1].name");
    let l = Setup::new(&format!(
        "{remote}url = \"https://a.example/v1\"\napi_key_env = \"UP_KEY\"\n"
    ))
    .load()
    .unwrap();
    assert!(l.warnings.iter().any(|w| w.key == "models[0].api_key_env"));
}

#[test]
fn the_spec_example_loads() {
    let spec = include_str!("../../../docs/specs/config.md");
    let example = spec.split("## Example (Mac test setup)").nth(1).unwrap();
    let toml = example.split("```toml").nth(1).unwrap();
    let setup = Setup::new(toml.split("```").next().unwrap());
    // The example is the Mac setup, on a Unix socket; elsewhere use a TCP bind.
    let setup = if cfg!(unix) {
        setup
    } else {
        setup
            .env("MANTHAN_SERVER__BIND", "127.0.0.1:8080")
            .env("MANTHAN_SERVER__TRUST_LOOPBACK_PROXY", "true")
    };
    let l = setup.load().unwrap();
    if cfg!(unix) {
        assert_eq!(
            l.config.server.bind,
            BindAddr::Unix("data/run/manthan.sock".into())
        );
    }
    assert_eq!(
        l.config.flags["auth"]["signup"]["mode"],
        json!("invite_only")
    );
}

/// Every key, default and env name of the `docs/specs/config.md` tables matches the schema.
#[test]
fn the_spec_tables_match_the_schema() {
    let spec = include_str!("../../../docs/specs/config.md");
    let shown = Setup::new("").load().unwrap().show();
    let mut seen = 0;
    for row in spec.lines().filter(|l| l.starts_with("| `")) {
        let cells: Vec<&str> = row.split(" | ").collect();
        let key = cells[0].trim_start_matches("| ").trim_matches('`');
        let Some(env) = cells.get(3).filter(|c| c.starts_with("`MANTHAN_")) else {
            continue;
        };
        let expected = format!("`MANTHAN_{}`", key.to_uppercase().replace('.', "__"));
        assert!(env.starts_with(&expected), "{key}: {env}");
        let entry = shown.iter().find(|e| e.key == key);
        let entry = entry.unwrap_or_else(|| panic!("{key} is not in the schema"));
        seen += 1;
        let default = cells[2].trim_matches('`');
        if matches!(default, "—" | "\"\"") || default.contains('→') {
            assert!(
                entry.value.is_null() || entry.value == "",
                "{key}: {:?}",
                entry.value
            );
        } else {
            let value: serde_json::Value = serde_json::from_str(default).unwrap();
            let duration = |v: &serde_json::Value| v.as_str().and_then(|s| parse_duration(s).ok());
            if let Some(d) = duration(&value) {
                assert_eq!(duration(&entry.value), Some(d), "{key}");
            } else {
                assert_eq!(entry.value, value, "{key}");
            }
        }
    }
    assert!(seen >= 45, "only {seen} rows were read");
}

/// Threat: T-LOCAL-03
#[test]
fn a_client_ip_header_needs_a_proven_proxy() {
    for header in ["x-forwarded-for", "cf-connecting-ip"] {
        let toml = format!("[server]\nclient_ip_header = \"{header}\"\n");
        Setup::new(&toml).rejects("server.client_ip_header");
        let s = Setup::new(&toml);
        let secret = s.file("proxy", "s3cret\n");
        assert!(
            s.env("MANTHAN_SERVER__PROXY_SECRET_FILE", &secret)
                .load()
                .is_ok()
        );
        let socket = Setup::new(&toml)
            .env("MANTHAN_SERVER__BIND", "unix:m.sock")
            .env("MANTHAN_EXPOSURE__PUBLIC_URL", "http://localhost:8080");
        // Without Unix sockets (Windows) the bind itself is the error.
        if cfg!(unix) {
            assert!(socket.load().is_ok());
        } else {
            socket.rejects("server.bind");
        }
    }
    let none = Setup::new("[server]\nclient_ip_header = \"none\"\n");
    assert!(none.load().is_ok());
}

#[test]
fn jwt_leeway_is_at_most_five_minutes() {
    let leeway = |text: &str| Setup::new(&format!("[auth.jwt]\nleeway = \"{text}\"\n"));
    assert!(leeway("0s").load().is_ok());
    assert!(leeway("5m").load().is_ok());
    leeway("5m1ms").rejects("auth.jwt.leeway");
}

/// A tunnel on a TCP bind needs the proxy secret, or the explicit
/// `server.trust_loopback_proxy`, which loads with a warning.
#[test]
fn tunnel_on_tcp_needs_a_proxy_secret_or_trust_loopback_proxy() {
    let toml = |trust: bool| {
        format!(
            "[server]\nbind = \"127.0.0.1:8080\"\ntrust_loopback_proxy = {trust}\n\
             [exposure]\nprovider = \"cloudflare-tunnel\"\npublic_url = \"https://a.example\"\n"
        )
    };
    Setup::new(&toml(false)).rejects("exposure.provider");
    let loaded = Setup::new(&toml(true)).load().unwrap();
    assert!(loaded.config.server.trust_loopback_proxy);
    assert!(
        loaded
            .warnings
            .iter()
            .any(|w| w.key == "server.trust_loopback_proxy"
                && w.message.contains("any local process")),
        "{:?}",
        loaded.warnings
    );
    let quiet = Setup::new("[server]\nbind = \"127.0.0.1:8080\"\n")
        .load()
        .unwrap();
    assert!(
        !quiet
            .warnings
            .iter()
            .any(|w| w.key == "server.trust_loopback_proxy")
    );
}

/// `ui.dev_proxy` is accepted and checked, but not implemented, so it warns.
#[test]
fn dev_proxy_is_checked_and_warns_that_it_is_ignored() {
    Setup::new("[ui]\ndev_proxy = \"ftp://127.0.0.1:5173\"\n").rejects("ui.dev_proxy");
    let loaded = Setup::new("[ui]\ndev_proxy = \"http://127.0.0.1:5173\"\n")
        .load()
        .unwrap();
    let warned = |l: &Loaded| l.warnings.iter().any(|w| w.key == "ui.dev_proxy");
    assert!(warned(&loaded), "{:?}", loaded.warnings);
    assert!(!warned(&Setup::new("").load().unwrap()));
}

/// Threat: T-CAT-01. The catalog base URL is https only, and host patterns are plain names.
#[test]
fn catalog_rejects_http_base_url() {
    Setup::new("[catalog.hf]\nbase_url = \"http://huggingface.co\"\n")
        .rejects("catalog.hf.base_url");
    Setup::new("[catalog.hf]\nbase_url = \"https://u:p@huggingface.co\"\n")
        .rejects("catalog.hf.base_url");
    Setup::new("[catalog.hf]\nbase_url = \"https://huggingface.co/x?y=1\"\n")
        .rejects("catalog.hf.base_url");
    Setup::new("[catalog.hf]\ndownload_hosts = [\"*\"]\n").rejects("catalog.hf.download_hosts");
    Setup::new("[catalog.hf]\ndownload_hosts = [\"a.com/x\"]\n")
        .rejects("catalog.hf.download_hosts");
    Setup::new("[catalog]\nmax_concurrent_downloads = 9\n")
        .rejects("catalog.max_concurrent_downloads");
    let ok = Setup::new(
        "[catalog.hf]\nbase_url = \"https://hf.example\"\ndownload_hosts = [\"*.hf.example\"]\n",
    );
    assert!(ok.load().is_ok());
}

/// Threat: T-CAT-04. The token is a secret: never in the TOML, read from a file, never shown.
#[test]
fn catalog_token_is_a_secret() {
    Setup::new("[catalog.hf]\ntoken = \"hf_x\"\n").rejects("catalog.hf.token");
    let s = Setup::new("");
    let file = s.file("hf", "hf_secret_value\n");
    let l = s
        .env("MANTHAN_CATALOG__HF__TOKEN_FILE", &file)
        .load()
        .unwrap();
    assert_eq!(
        l.config
            .catalog
            .hf
            .token
            .as_ref()
            .map(|t| t.expose().clone()),
        Some("hf_secret_value".to_owned())
    );
    assert!(!format!("{:?}", l.config).contains("hf_secret_value"));
    let shown = format!("{:?}", l.show());
    assert!(!shown.contains("hf_secret_value"));
}

#[test]
fn catalog_and_ollama_model_names_are_reserved() {
    for name in ["catalog", "ollama"] {
        let toml = format!("[[models]]\nname = \"{name}\"\nbackend = \"mock\"\n");
        Setup::new(&toml).rejects("models[0].name");
    }
}

#[test]
fn identity_providers_come_from_config_with_secrets_from_env_or_files() {
    let toml = r#"
[auth.identity_providers.corp]
kind = "oidc"
preset = "keycloak"
display_name = "Corp"
jit_provisioning = true

[auth.identity_providers.corp.settings]
issuer = "https://sso.example.test/realms/corp"
client_id = "manthan"
group_roles = [{ group = "devs", org = "acme", role = "member" }]

[auth.identity_providers.directory]
kind = "ldap"
settings = { url = "ldaps://ldap.example.test", bind_dn = "cn=svc" }
"#;
    let s = Setup::new(toml);
    let bind = s.file("bind", "pw\n");
    let s = s
        .env(
            "MANTHAN_AUTH__IDENTITY_PROVIDERS__CORP__CLIENT_SECRET",
            "s3cret",
        )
        .env(
            "MANTHAN_AUTH__IDENTITY_PROVIDERS__DIRECTORY__BIND_PASSWORD_FILE",
            &bind,
        )
        .env("MANTHAN_SECRETS__SEALING_KEY", "a,b");
    let loaded = s.load().unwrap();
    let corp = &loaded.config.auth.identity_providers["corp"];
    assert_eq!(corp.settings["client_id"], "manthan");
    assert_eq!(corp.settings["group_roles"][0]["role"], "member");
    assert!(corp.jit_provisioning);
    assert_eq!(corp.client_secret.as_ref().unwrap().expose(), "s3cret");
    let directory = &loaded.config.auth.identity_providers["directory"];
    assert_eq!(directory.bind_password.as_ref().unwrap().expose(), "pw");
    assert_eq!(
        loaded.config.secrets.sealing_key.as_ref().unwrap().expose(),
        "a,b"
    );

    // Secrets never in the file; a kind is required; names are lowercase.
    let in_file = "[auth.identity_providers.corp]\nkind = \"oidc\"\nclient_secret = \"x\"\n";
    Setup::new(in_file).rejects("auth.identity_providers.corp.client_secret");
    Setup::new("[secrets]\nsealing_key = \"x\"\n").rejects("secrets.sealing_key");
    Setup::new("[auth.identity_providers.corp]\ndisplay_name = \"x\"\n")
        .rejects("auth.identity_providers.corp.kind");
    Setup::new("[auth.identity_providers.Corp]\nkind = \"oidc\"\n")
        .rejects("auth.identity_providers.Corp");
}

#[test]
fn cluster_mode_needs_postgres_valkey_and_a_shared_signing_key() {
    let cluster = "[cluster]\nmode = \"cluster\"\n";
    let s = Setup::new(cluster);
    let errors = s.load().unwrap_err().to_string();
    for key in ["cluster.valkey_url", "database.url", "auth.jwt.key_file"] {
        assert!(errors.contains(key), "{key}: {errors}");
    }
    Setup::new("[cluster]\nvalkey_url = \"redis://127.0.0.1:6379\"\n")
        .rejects("cluster.valkey_url");
    let s = Setup::new(cluster);
    let key = s.file("jwt.pem", "not checked here\n");
    let url = s.file("valkey", "redis://127.0.0.1:6379/0\n");
    let loaded = s
        .env("MANTHAN_CLUSTER__VALKEY_URL_FILE", &url)
        .env("MANTHAN_DATABASE__URL", "postgres://m@127.0.0.1:5432/m")
        .env("MANTHAN_AUTH__JWT__KEY_FILE", &key)
        .load()
        .unwrap();
    let c = &loaded.config.cluster;
    assert!(c.is_cluster());
    assert_eq!(
        c.valkey_url.as_ref().unwrap().expose(),
        "redis://127.0.0.1:6379/0"
    );
    assert!(loaded.warnings.iter().any(|w| w.key == "files.store"));
    let shown = loaded.show();
    let url = shown
        .iter()
        .find(|e| e.key == "cluster.valkey_url")
        .unwrap();
    assert_eq!(url.value, "<redacted>");
    let s = Setup::new("[cluster]\nkey_prefix = \"a b\"\nleader_lease = \"1s\"\n");
    s.rejects("cluster.key_prefix");
    Setup::new("[cluster]\nleader_lease = \"1s\"\n").rejects("cluster.leader_lease");
    Setup::new("[database]\nmin_connections = 9\n").rejects("database.min_connections");
}

#[test]
fn internal_hosts_and_worker_networks_load_and_bad_hosts_are_refused() {
    let setup = Setup::new(
        "[server]\ninternal_hosts = [\"manthan\", \"manthan.default.svc\", \"10.0.0.7\"]\n\
         [cluster.workers]\nallowed_networks = [\"100.64.0.0/10\", \"fd7a:115c:a1e0::/48\"]\n",
    );
    let config = setup.load().unwrap().config;
    assert_eq!(
        config.server.internal_hosts,
        ["manthan", "manthan.default.svc", "10.0.0.7"]
    );
    assert_eq!(config.cluster.workers.allowed_networks.len(), 2);
    let env = Setup::new("").env(
        "MANTHAN_CLUSTER__WORKERS__ALLOWED_NETWORKS",
        "[\"10.0.0.0/8\"]",
    );
    let config = env.load().unwrap().config;
    assert_eq!(config.cluster.workers.allowed_networks.len(), 1);
    for bad in ["manthan:8080", "*.svc", "http://manthan", "", "a b"] {
        let setup = Setup::new(&format!("[server]\ninternal_hosts = [\"{bad}\"]\n"));
        setup.rejects("server.internal_hosts[0]");
    }
}
