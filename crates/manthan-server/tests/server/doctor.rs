//! `doctor`: read-only checks, ok/warn/fail lines with fix hints, JSON, and the SSE check
//! end to end against the real server and against a mock that cuts the stream.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use manthan_config::{CliOverrides, LoadOptions, Loaded, Secret};
use manthan_protocol::manthan::Role;
use manthan_server::commands;
use manthan_server::doctor::{self, DoctorOptions, Report, Status};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use crate::common::*;

const KEY_FILE_SECRET: &str = "mk_test_doctor_key_never_printed";

fn offline() -> DoctorOptions {
    DoctorOptions {
        offline: true,
        timeout: Duration::from_secs(5),
        ..DoctorOptions::default()
    }
}

async fn run(loaded: &Loaded, options: &DoctorOptions) -> (Report, String) {
    let report = doctor::run(loaded, &BTreeMap::new(), options).await;
    let mut out = Vec::new();
    report.write_text(&mut out).unwrap();
    (report, String::from_utf8(out).unwrap())
}

fn statuses(report: &Report, check: &str) -> Vec<Status> {
    report
        .findings
        .iter()
        .filter(|f| f.check == check)
        .map(|f| f.status)
        .collect()
}

/// The test config again, with `server.bind` and `exposure.public_url` as CLI overrides.
fn with(loaded: &Loaded, bind: Option<String>, public_url: Option<String>) -> Loaded {
    let options = LoadOptions {
        path: Some(loaded.file.clone()),
        env: BTreeMap::new(),
        cli: CliOverrides {
            bind,
            public_url,
            ..CliOverrides::default()
        },
    };
    manthan_config::load(&options).unwrap()
}

#[tokio::test]
async fn a_migrated_setup_passes_and_json_matches() {
    let (_tmp, loaded) = config("");
    commands::migrate(&loaded, &mut Vec::new()).await.unwrap();
    let (report, text) = run(&loaded, &offline()).await;
    assert!(!report.failed(), "{text}");
    assert!(
        text.contains("reachable (read-only), migrations current"),
        "{text}"
    );
    assert!(text.contains("[skip] public-url: --offline"), "{text}");
    assert!(text.contains("[skip] sse: --offline"), "{text}");
    assert!(text.contains("[ok  ] memory: always-loaded"), "{text}");
    assert!(text.contains("doctor: "), "{text}");
    let json = report.to_json();
    assert_eq!(json["ok"], true);
    let checks: BTreeSet<&str> = json["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["check"].as_str().unwrap())
        .collect();
    for check in ["config", "database", "memory", "listener", "sse"] {
        assert!(checks.contains(check), "{check} missing: {json}");
    }

    let mut out = Vec::new();
    let options = DoctorOptions {
        json: true,
        ..offline()
    };
    doctor::doctor(&loaded, &BTreeMap::new(), &options, &mut out)
        .await
        .unwrap();
    let printed: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(printed["ok"], true);
}

/// Read-only: a missing database is reported, not created, and neither is `data.dir`.
#[tokio::test]
async fn doctor_creates_nothing() {
    let (tmp, loaded) = config("");
    let (report, text) = run(&loaded, &offline()).await;
    assert!(report.failed(), "{text}");
    assert!(text.contains("[FAIL] database:"), "{text}");
    assert!(text.contains("cannot be opened read-only"), "{text}");
    assert!(
        text.contains("(fix: run `manthan-server migrate`"),
        "{text}"
    );
    assert!(!tmp.path().join("data").exists(), "doctor created data.dir");
    assert!(!tmp.path().join("models").exists());

    let mut out = Vec::new();
    let result = doctor::doctor(&loaded, &BTreeMap::new(), &offline(), &mut out).await;
    assert!(result.is_err(), "a fail makes the command fail");
}

#[cfg(unix)]
#[tokio::test]
async fn pending_migrations_and_an_open_data_dir_fail_with_hints() {
    use std::os::unix::fs::PermissionsExt as _;
    let (tmp, loaded) = config("");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();
    let db = data.join("manthan.db");
    std::fs::write(&db, "").unwrap();
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (report, text) = run(&loaded, &offline()).await;
    assert!(report.failed());
    assert!(
        text.contains("has mode 755, expected 700 (fix: chmod 700"),
        "{text}"
    );
    assert!(
        text.contains("manthan.db has mode 644, expected 600"),
        "{text}"
    );
    assert!(text.contains("pending migration(s)"), "{text}");
    // The test config has auto_migrate = true: serve would apply them, so only a warning.
    assert!(text.contains("serve applies them at start"), "{text}");
    let mode = std::fs::metadata(&db).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644, "doctor changed a file mode");
    assert_eq!(
        std::fs::metadata(&db).unwrap().len(),
        0,
        "doctor wrote the database"
    );
    assert!(
        !data.join("manthan.db-wal").exists(),
        "doctor switched to WAL"
    );
}

#[tokio::test]
async fn skip_and_model_files_and_checksums() {
    let extra = r#"
[[models]]
name = "local-llm"
backend = "llama_server"
path = "m-00001-of-00002.gguf"
sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
capabilities = ["chat"]
load_mode = "on_demand"

[[models]]
name = "missing-llm"
backend = "llama_server"
path = "nowhere.gguf"
capabilities = ["chat"]
load_mode = "on_demand"
"#;
    let (tmp, loaded) = config(extra);
    commands::migrate(&loaded, &mut Vec::new()).await.unwrap();
    let models = tmp.path().join("models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(models.join("m-00001-of-00002.gguf"), "abc").unwrap();
    let options = DoctorOptions {
        skip: ["llama-server".to_owned()].into(),
        ..offline()
    };
    let (_, text) = run(&loaded, &options).await;
    assert!(
        text.contains("[skip] llama-server: skipped with --skip"),
        "{text}"
    );
    assert!(
        text.contains("[ok  ] models: local-llm: 1 file(s)"),
        "{text}"
    );
    assert!(
        text.contains("[FAIL] models: missing-llm: nowhere.gguf"),
        "{text}"
    );
    assert!(text.contains("missing-llm: a file has no sha256"), "{text}");
    assert!(
        text.contains("[ok  ] checksums: local-llm: 1 file(s) match"),
        "{text}"
    );

    std::fs::write(models.join("m-00001-of-00002.gguf"), "abd").unwrap();
    let (_, text) = run(&loaded, &options).await;
    assert!(
        text.contains("[FAIL] checksums: local-llm: m-00001-of-00002.gguf: model file checksum"),
        "{text}"
    );
}

#[tokio::test]
async fn the_memory_budget_is_checked() {
    let extra = r#"
[[models]]
name = "huge"
backend = "mock"
capabilities = ["chat"]
load_mode = "on_demand"
memory_estimate_mb = 20000

[flags.models]
memory_budget_mb = 1024
"#;
    let (_tmp, loaded) = config(extra);
    commands::migrate(&loaded, &mut Vec::new()).await.unwrap();
    let (report, text) = run(&loaded, &offline()).await;
    assert_eq!(statuses(&report, "memory")[0], Status::Fail, "{text}");
    assert!(text.contains("huge (~20000 MiB) cannot load"), "{text}");
    assert!(text.contains("raise models.memory_budget_mb"), "{text}");
}

#[tokio::test]
async fn the_key_comes_from_a_file_or_env_and_is_never_printed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("key");
    std::fs::write(&file, format!("{KEY_FILE_SECRET}\nignored\n")).unwrap();
    let args = manthan_server::cli::DoctorArgs {
        api_key_file: Some(file),
        api_key_env: doctor::API_KEY_ENV.to_owned(),
        timeout: 3,
        sse_timeout: 3,
        ..Default::default()
    };
    let options = DoctorOptions::from_args(&args, &BTreeMap::new()).unwrap();
    assert_eq!(
        options
            .api_key
            .as_ref()
            .map(Secret::expose)
            .map(String::as_str),
        Some(KEY_FILE_SECRET)
    );
    assert!(!format!("{options:?}").contains(KEY_FILE_SECRET));

    let env = BTreeMap::from([("MY_KEY".to_owned(), " from-env \n".to_owned())]);
    let args = manthan_server::cli::DoctorArgs {
        api_key_env: "MY_KEY".to_owned(),
        timeout: 3,
        sse_timeout: 3,
        ..Default::default()
    };
    let options = DoctorOptions::from_args(&args, &env).unwrap();
    assert_eq!(
        options
            .api_key
            .as_ref()
            .map(Secret::expose)
            .map(String::as_str),
        Some("from-env")
    );
}

/// The real server with the mock model: the listener is recognised as Manthan, `/healthz` and
/// one SSE stream work through `public_url`; a wrong key fails with a hint and is not printed.
#[tokio::test]
async fn sse_streams_end_to_end_through_the_public_url() {
    let (_tmp, loaded) = config("");
    let running = start(loaded.clone()).await;
    user(&running, "doc@example.test", Role::Member).await;
    let token = login(&running, "doc@example.test").await;
    let (status, created) = call(
        &running,
        Method::POST,
        "/v1/me/api-keys",
        &token,
        Some(json!({"name": "doctor"})),
    )
    .await;
    assert_eq!(status, 201, "{created}");
    let key = created["key"].as_str().unwrap().to_owned();
    let addr = running.addr.unwrap();
    let probed = with(&loaded, Some(addr.to_string()), Some(base(&running)));

    let options = DoctorOptions {
        api_key: Some(Secret::new(key.clone())),
        timeout: Duration::from_secs(10),
        sse_timeout: Duration::from_secs(30),
        ..DoctorOptions::default()
    };
    let (report, text) = run(&probed, &options).await;
    assert!(!report.failed(), "{text}");
    assert!(
        text.contains("is in use by a running Manthan server (/healthz ok)"),
        "{text}"
    );
    assert!(text.contains("/healthz: 200 ok in"), "{text}");
    assert!(text.contains(&format!("[ok  ] sse: {MODEL}: ")), "{text}");
    assert!(text.contains("and [DONE] through"), "{text}");
    assert!(!text.contains(&key), "the key was printed");

    let wrong = DoctorOptions {
        api_key: Some(Secret::new(KEY_FILE_SECRET.to_owned())),
        ..options.clone()
    };
    let (report, text) = run(&probed, &wrong).await;
    assert!(report.failed());
    assert!(text.contains("[FAIL] sse: POST"), "{text}");
    assert!(text.contains("HTTP 401"), "{text}");
    assert!(text.contains("the API key is wrong"), "{text}");
    assert!(!text.contains(KEY_FILE_SECRET), "the key was printed");

    let none = DoctorOptions {
        api_key: None,
        ..options
    };
    let (_, text) = run(&probed, &none).await;
    assert!(text.contains("[skip] sse: no API key in $"), "{text}");
    running.shutdown().await;
}

/// A mock that answers `/healthz` like something else and cuts the SSE stream before `[DONE]`.
async fn mock_server() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = vec![0; 8192];
                let n = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
                let reply = if request.starts_with("GET /healthz") {
                    "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 2\r\n\
                     connection: close\r\n\r\nok"
                        .to_owned()
                } else {
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\
                     \r\ndata: {\"choices\":[{\"delta\":{\"content\":\"O\"}}]}\n\n"
                        .to_owned()
                };
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    addr
}

#[tokio::test]
async fn a_foreign_listener_and_a_cut_stream_fail() {
    let (_tmp, loaded) = config("");
    commands::migrate(&loaded, &mut Vec::new()).await.unwrap();
    let addr = mock_server().await;
    let probed = with(
        &loaded,
        Some(addr.to_string()),
        Some(format!("http://{addr}")),
    );
    let options = DoctorOptions {
        api_key: Some(Secret::new(KEY_FILE_SECRET.to_owned())),
        timeout: Duration::from_secs(5),
        sse_timeout: Duration::from_secs(5),
        ..DoctorOptions::default()
    };
    let (report, text) = run(&probed, &options).await;
    assert!(report.failed());
    assert!(text.contains("is in use by another program"), "{text}");
    assert!(
        text.contains("(fix: stop that program or change server.bind)"),
        "{text}"
    );
    assert!(
        text.contains("[FAIL] public-url: GET") && text.contains("HTTP 200 OK"),
        "{text}"
    );
    assert!(
        text.contains("stream ended after 1 chunk(s) without [DONE]"),
        "{text}"
    );
    assert!(!text.contains(KEY_FILE_SECRET));
}

/// The test config again with `env` as the environment layer.
fn with_env(loaded: &Loaded, env: &[(&str, &str)]) -> Loaded {
    let options = LoadOptions {
        path: Some(loaded.file.clone()),
        env: env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        cli: CliOverrides::default(),
    };
    manthan_config::load(&options).unwrap()
}

fn details(report: &Report, check: &str, status: Status) -> Vec<String> {
    report
        .findings
        .iter()
        .filter(|f| f.check == check && f.status == status)
        .map(|f| f.detail.clone())
        .collect()
}

/// T-NET-01: a tunnel needs an https `public_url`. The config is refused before any check runs,
/// so `doctor` exits non-zero and names the setting.
#[tokio::test]
async fn doctor_rejects_http_public_url_with_tunnel_provider() {
    let extra = "\n[exposure]\nprovider = \"tailscale-funnel\"\npublic_url = \"http://manthan.example.test\"\n";
    let (_tmp, loaded) = config("");
    let text = std::fs::read_to_string(&loaded.file).unwrap() + extra;
    std::fs::write(&loaded.file, text).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_manthan-server"))
        .arg("--config")
        .arg(&loaded.file)
        .args(["doctor", "--offline"])
        .env_clear()
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("exposure.public_url"), "{stderr}");
    assert!(stderr.contains("https"), "{stderr}");
}

/// T-NET-03: doctor says where the client IP comes from and who may set it, and warns when any
/// local process can. (The end-to-end check through the tunnel is not automated.)
#[tokio::test]
async fn doctor_reports_who_may_set_the_client_ip() {
    let (tmp, loaded) = config("");
    let (report, _) = run(&loaded, &offline()).await;
    assert!(
        details(&report, "config", Status::Ok)
            .iter()
            .any(|d| d == "client IP: the peer address (no forwarding header)"),
        "{:?}",
        report.findings
    );

    let tunnel = [
        ("MANTHAN_EXPOSURE__PROVIDER", "tailscale-funnel"),
        (
            "MANTHAN_EXPOSURE__PUBLIC_URL",
            "https://manthan.example.test",
        ),
    ];
    let trusting = with_env(
        &loaded,
        &[
            tunnel[0],
            tunnel[1],
            ("MANTHAN_SERVER__TRUST_LOOPBACK_PROXY", "true"),
        ],
    );
    let (report, _) = run(&trusting, &offline()).await;
    let warned = details(&report, "config", Status::Warn);
    assert!(
        warned.iter().any(|d| d.starts_with(
            "client IP: x-forwarded-for (rightmost untrusted entry), believed from any loopback peer"
        ) && d.contains("any local process can set its client IP")),
        "{warned:?}"
    );

    let secret = tmp.path().join("proxy-secret");
    std::fs::write(&secret, "s3cret-proxy-value\n").unwrap();
    let secret = secret.display().to_string();
    let with_secret = with_env(
        &loaded,
        &[
            tunnel[0],
            tunnel[1],
            ("MANTHAN_SERVER__PROXY_SECRET_FILE", &secret),
        ],
    );
    let (report, _) = run(&with_secret, &offline()).await;
    assert!(
        details(&report, "config", Status::Ok)
            .iter()
            .any(|d| d.ends_with("believed from requests carrying x-manthan-proxy-secret")),
        "{:?}",
        report.findings
    );
}

/// T-LOCAL-01: the running user and the owner of `data.dir` are printed with the file modes; a
/// login user is a warning once the server is exposed.
#[tokio::test]
async fn doctor_reports_service_user_and_file_modes() {
    let (_tmp, loaded) = config("");
    commands::migrate(&loaded, &mut Vec::new()).await.unwrap();
    let env = BTreeMap::from([
        ("USER".to_owned(), "svc-tester".to_owned()),
        ("USERNAME".to_owned(), "svc-tester".to_owned()),
    ]);
    let report = doctor::run(&loaded, &env, &offline()).await;
    let files = details(&report, "files", Status::Ok);
    assert!(
        files.iter().any(|d| d.starts_with("running as svc-tester")),
        "{files:?}"
    );
    #[cfg(unix)]
    {
        let uid = rustix::process::getuid().as_raw();
        assert!(
            files
                .iter()
                .any(|d| d.contains(&format!("(uid {uid}), data.dir owned by uid {uid}"))),
            "{files:?}"
        );
        assert!(files.iter().any(|d| d.contains("is 700")), "{files:?}");

        let exposed = with_env(
            &loaded,
            &[
                ("MANTHAN_EXPOSURE__PROVIDER", "tailscale-funnel"),
                (
                    "MANTHAN_EXPOSURE__PUBLIC_URL",
                    "https://manthan.example.test",
                ),
                ("MANTHAN_SERVER__TRUST_LOOPBACK_PROXY", "true"),
            ],
        );
        let report = doctor::run(&exposed, &env, &offline()).await;
        let warned = details(&report, "files", Status::Warn)
            .iter()
            .any(|d| d.contains("a login user, and the server is exposed"));
        let passwd = std::fs::read_to_string("/etc/passwd").ok();
        assert_eq!(warned, doctor::is_login_user(uid, passwd.as_deref()));
    }
    assert!(doctor::is_login_uid(1000) && !doctor::is_login_uid(0));
    assert!(!doctor::is_login_uid(65534));
}

/// A user without a login shell (the container image's uid 10001, a service account) is not
/// called a login user, whatever its uid; a user missing from the file falls back to the uid.
#[test]
fn a_user_without_a_login_shell_is_not_a_login_user() {
    let passwd = "root:x:0:0:root:/root:/bin/bash\n\
                  manthan:x:10001:10001::/home/manthan:/usr/sbin/nologin\n\
                  svc:x:10002:10002::/:/bin/false\n\
                  alice:x:10003:10003:Alice:/home/alice:/bin/zsh\n";
    assert!(!doctor::is_login_user(10001, Some(passwd)));
    assert!(!doctor::is_login_user(10002, Some(passwd)));
    assert!(doctor::is_login_user(10003, Some(passwd)));
    assert!(!doctor::is_login_user(0, Some(passwd)));
    assert_eq!(
        doctor::is_login_user(10004, Some(passwd)),
        doctor::is_login_uid(10004)
    );
    assert_eq!(
        doctor::is_login_user(10001, None),
        doctor::is_login_uid(10001)
    );
}

/// T-LOCAL-02: a config file other users may write is a warning naming the file.
#[cfg(unix)]
#[tokio::test]
async fn doctor_warns_group_or_world_writable_config() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_tmp, loaded) = config("");
    let (report, _) = run(&loaded, &offline()).await;
    assert!(
        !details(&report, "config", Status::Warn)
            .iter()
            .any(|d| d.contains("other users can change it"))
    );
    for mode in [0o620, 0o602] {
        std::fs::set_permissions(&loaded.file, std::fs::Permissions::from_mode(mode)).unwrap();
        let (report, _) = run(&loaded, &offline()).await;
        let want = format!(
            "{} has mode {mode:o}: other users can change it",
            loaded.file.display()
        );
        assert!(
            details(&report, "config", Status::Warn).contains(&want),
            "{:?}",
            report.findings
        );
    }
}

/// T-LOCAL-02 on Windows: an ACL entry for Everyone on the config is a warning.
#[cfg(not(unix))]
#[tokio::test]
async fn doctor_warns_group_or_world_writable_config() {
    let (_tmp, loaded) = config("");
    manthan_os::fs::restrict_file(&loaded.file).unwrap();
    let warned = |report: &Report| {
        details(report, "config", Status::Warn)
            .iter()
            .any(|d| d.contains("other users can change it"))
    };
    let (report, _) = run(&loaded, &offline()).await;
    assert!(!warned(&report), "{:?}", report.findings);
    manthan_os::fs::testing::loosen(&loaded.file).unwrap();
    let (report, _) = run(&loaded, &offline()).await;
    assert!(warned(&report), "{:?}", report.findings);
}

/// T-SIDE-04: a model file without `sha256` is a warning: its content is never verified.
#[tokio::test]
async fn doctor_warns_model_without_sha256() {
    let extra = r#"
[[models]]
name = "unpinned"
backend = "llama_server"
path = "unpinned.gguf"
capabilities = ["chat"]
load_mode = "on_demand"
"#;
    let (tmp, loaded) = config(extra);
    let models = tmp.path().join("models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(models.join("unpinned.gguf"), "abc").unwrap();
    let options = DoctorOptions {
        skip: ["llama-server".to_owned()].into(),
        ..offline()
    };
    let (report, _) = run(&loaded, &options).await;
    assert!(
        details(&report, "models", Status::Warn)
            .iter()
            .any(|d| d == "unpinned: a file has no sha256, so its content is not verified"),
        "{:?}",
        report.findings
    );
    assert_eq!(statuses(&report, "checksums"), [Status::Skip]);
}

/// T-SIDE-07: a relative `llama-server` binary is looked up in `PATH`, which is a warning.
#[tokio::test]
async fn doctor_warns_relative_llama_server_binary() {
    let extra = r#"
[[models]]
name = "local-llm"
backend = "llama_server"
path = "local.gguf"
capabilities = ["chat"]
load_mode = "on_demand"
"#;
    let (tmp, loaded) = config(extra);
    let relative = |report: &Report| {
        details(report, "llama-server", Status::Warn)
            .iter()
            .any(|d| d.ends_with("is looked up in PATH"))
    };
    let env = BTreeMap::from([("PATH".to_owned(), String::new())]);
    let report = doctor::run(&loaded, &env, &offline()).await;
    assert!(relative(&report), "{:?}", report.findings);

    let absolute = tmp.path().join("bin").join("llama-server");
    let absolute = absolute.display().to_string();
    let pinned = with_env(
        &loaded,
        &[("MANTHAN_BACKENDS__LLAMA_SERVER__BINARY", &absolute)],
    );
    let report = doctor::run(&pinned, &env, &offline()).await;
    assert!(!relative(&report), "{:?}", report.findings);
    assert!(statuses(&report, "llama-server").contains(&Status::Fail));
}

/// T-DATA-01: a database, key or `mail.log` other users can read fails `files`, naming the file
/// and the `chmod` that fixes it.
#[cfg(unix)]
#[tokio::test]
async fn doctor_fails_on_world_readable_secret_files() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_tmp, loaded) = config("");
    commands::migrate(&loaded, &mut Vec::new()).await.unwrap();
    let dir = &loaded.config.data.dir;
    let key = loaded.config.jwt_key_file();
    std::fs::write(&key, "not a real key").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (report, _) = run(&loaded, &offline()).await;
    assert!(
        !statuses(&report, "files").contains(&Status::Fail),
        "{:?}",
        report.findings
    );

    let db = dir.join("manthan.db");
    for file in [&key, &db] {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let (report, text) = run(&loaded, &offline()).await;
    let failed = details(&report, "files", Status::Fail);
    for file in [&key, &db] {
        let want = format!("{} has mode 644, expected 600", file.display());
        assert!(failed.contains(&want), "{failed:?}");
        assert!(
            text.contains(&format!("chmod 600 {}", file.display())),
            "{text}"
        );
    }
    assert!(report.failed());
}

/// T-DATA-01 on Windows: a database or key whose ACL lets Everyone read fails `files`, naming
/// the file and the `icacls` that fixes it.
#[cfg(not(unix))]
#[tokio::test]
async fn doctor_fails_on_world_readable_secret_files() {
    let (_tmp, loaded) = config("");
    commands::migrate(&loaded, &mut Vec::new()).await.unwrap();
    let dir = &loaded.config.data.dir;
    let key = loaded.config.jwt_key_file();
    manthan_os::fs::write_new_private(&key, b"not a real key").unwrap();
    let (report, _) = run(&loaded, &offline()).await;
    assert!(
        !statuses(&report, "files").contains(&Status::Fail),
        "{:?}",
        report.findings
    );
    let db = dir.join("manthan.db");
    for file in [&key, &db] {
        manthan_os::fs::testing::loosen(file).unwrap();
    }
    let (report, text) = run(&loaded, &offline()).await;
    let failed = details(&report, "files", Status::Fail);
    for file in [&key, &db] {
        let name = file.display().to_string();
        assert!(
            failed
                .iter()
                .any(|d| d.starts_with(&name) && d.contains("owner-only ACL")),
            "{failed:?}"
        );
        assert!(text.contains(&format!("icacls \"{name}\"")), "{text}");
    }
    assert!(report.failed());
}

#[tokio::test]
async fn providers_without_a_sealing_key_are_reported() {
    let extra = r#"
[auth.identity_providers.corp]
kind = "oidc"
settings = { issuer = "https://idp.example.test", client_id = "manthan" }
"#;
    let (_tmp, loaded) = config(extra);
    let (_, text) = run(&loaded, &offline()).await;
    assert!(text.contains("secrets.sealing_key is not"), "{text}");
}
