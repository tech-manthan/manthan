//! Two replicas of the real binary on one Postgres and one Valkey, used alternately: what one
//! replica does, the other sees at once.
//!
//! Needs the feature `cluster-tests`, a Postgres server in `MANTHAN_TEST_POSTGRES_URL` (a new
//! database is made on it and dropped after) and `valkey-server` on PATH (or in
//! `MANTHAN_TEST_VALKEY_SERVER`). `just test-cluster` runs it.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use manthan_cluster::testing::ValkeyServer;
use serde_json::{Value, json};
use sqlx::Connection as _;

const PASSWORD: &str = "correct-horse-battery-9";
const MODEL: &str = "mock-chat";

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn server() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_manthan-server"));
    command.env_clear();
    command
}

/// One replica: its config, its data folder, its log, its process.
struct Replica {
    name: &'static str,
    port: u16,
    config: PathBuf,
    log: PathBuf,
    child: Option<Child>,
}

impl Replica {
    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn start(&mut self) {
        let log = std::fs::File::create(&self.log).unwrap();
        let child = server()
            .arg("--config")
            .arg(&self.config)
            .arg("serve")
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        self.child = Some(child);
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Kills it without a clean shutdown (no lease is released).
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    async fn wait_ready(&mut self) {
        let client = reqwest::Client::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if let Some(child) = self.child.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                panic!(
                    "replica {} exited ({status}); log:\n{}",
                    self.name,
                    self.log()
                );
            }
            if let Ok(r) = client.get(format!("{}/readyz", self.base())).send().await
                && r.status().is_success()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("replica {} not ready; log:\n{}", self.name, self.log());
    }
}

impl Drop for Replica {
    fn drop(&mut self) {
        self.kill();
    }
}

#[allow(clippy::too_many_arguments)]
fn write_config(
    dir: &Path,
    name: &str,
    port: u16,
    db_url: &str,
    valkey_url: &str,
    jwt_key: &Path,
    sealing_key: &Path,
    public_url: &str,
) -> PathBuf {
    let data = dir.join(name);
    std::fs::create_dir_all(&data).unwrap();
    let root = data.display().to_string().replace('\\', "/");
    let mode = if name == "seed" { "single" } else { "cluster" };
    let toml = format!(
        r#"
[server]
bind = "127.0.0.1:{port}"
shutdown_grace = "1s"

[exposure]
public_url = "{public_url}"

[data]
dir = "{root}/data"

[database]
url_file = "{root}/db-url"
auto_migrate = false

[backends]
models_dir = "{root}/models"

[telemetry]
log_format = "json"

[telemetry.metrics]
bind = ""

[auth.jwt]
key_file = "{jwt}"

[secrets]
sealing_key_file = "{sealing}"

[cluster]
mode = "{mode}"
node_id = "{name}"
valkey_url_file = "{root}/valkey-url"
leader_lease = "2s"
job_interval = "1s"
flags_poll_interval = "60s"

[[models]]
name = "{MODEL}"
backend = "mock"
capabilities = ["chat", "completions"]
load_mode = "always"

[flags.auth.signup]
hide_existing_accounts = false

[flags.auth.email_verification]
required = false

[flags.ops]
log_level = "debug"
"#,
        jwt = jwt_key.display().to_string().replace('\\', "/"),
        sealing = sealing_key.display().to_string().replace('\\', "/"),
    );
    std::fs::write(data.join("db-url"), db_url).unwrap();
    std::fs::write(data.join("valkey-url"), valkey_url).unwrap();
    private(&data.join("db-url"));
    private(&data.join("valkey-url"));
    let file = data.join("manthan.toml");
    std::fs::write(&file, toml).unwrap();
    file
}

fn private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn run(config: &Path, args: &[&str], stdin: Option<&str>) -> String {
    let mut child = server()
        .arg("--config")
        .arg(config)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(text) = stdin {
        use std::io::Write as _;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{args:?} failed:\n{out}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    out
}

async fn call(
    base: &str,
    method: reqwest::Method,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let mut request = reqwest::Client::new().request(method, format!("{base}{path}"));
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let text = response.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn login(base: &str, email: &str) -> String {
    let body = json!({"email": email, "password": PASSWORD, "token_delivery": "body"});
    let (status, answer) = call(base, reqwest::Method::POST, "/auth/login", None, Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    answer["access_token"].as_str().unwrap().to_owned()
}

async fn chat(base: &str, key: &str) -> u16 {
    let body =
        json!({"model": MODEL, "messages": [{"role": "user", "content": "hi"}], "max_tokens": 4});
    call(
        base,
        reqwest::Method::POST,
        "/v1/chat/completions",
        Some(key),
        Some(body),
    )
    .await
    .0
}

/// Polls `check` every 20 ms for at most `within`; returns how long it took.
async fn within<F, Fut>(what: &str, within: Duration, mut check: F) -> Duration
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = Instant::now();
    while start.elapsed() < within {
        if check().await {
            return start.elapsed();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what}: not within {within:?}");
}

/// The jobs one replica's log says it led, and how often each ran there.
fn job_runs(log: &str, job: &str) -> (bool, usize) {
    let mine = |line: &&str| line.contains(&format!("\"job\":\"{job}\""));
    let led = log
        .lines()
        .filter(mine)
        .any(|l| l.contains("leading background job") && !l.contains("no longer"));
    let ran = log
        .lines()
        .filter(mine)
        .filter(|l| l.contains("background job ran"))
        .count();
    (led, ran)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn two_replicas_share_sessions_keys_limits_flags_and_jobs() {
    let pg = std::env::var("MANTHAN_TEST_POSTGRES_URL")
        .expect("the cluster test needs MANTHAN_TEST_POSTGRES_URL");
    let server_opts: sqlx::postgres::PgConnectOptions = pg.parse().unwrap();
    let db_name = format!("manthan_cluster_{}", uuid::Uuid::now_v7().simple());
    let mut admin_conn = sqlx::PgConnection::connect_with(&server_opts)
        .await
        .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {db_name}")))
        .execute(&mut admin_conn)
        .await
        .unwrap();
    let db_url =
        sqlx::ConnectOptions::to_url_lossy(&server_opts.clone().database(&db_name)).to_string();

    let valkey = ValkeyServer::start(None).await;
    let tmp = tempfile::tempdir().unwrap();
    let sealing_key = tmp.path().join("sealing.key");
    std::fs::write(
        &sealing_key,
        manthan_auth::sealer::new_sealing_key().expose(),
    )
    .unwrap();
    private(&sealing_key);
    let public_url = format!("http://127.0.0.1:{}", free_port());

    // Migrate once and make the shared signing key (a single-mode run generates it).
    let seed_data = tmp.path().join("seed");
    let jwt_key = seed_data.join("data").join("jwt-ed25519.pem");
    let seed = write_config(
        tmp.path(),
        "seed",
        free_port(),
        &db_url,
        &valkey.url(),
        &tmp.path().join("missing.pem"),
        &sealing_key,
        &public_url,
    );
    let text = std::fs::read_to_string(&seed)
        .unwrap()
        .replace("[auth.jwt]\nkey_file", "[auth.jwt]\n# key_file");
    std::fs::write(&seed, text).unwrap();
    run(&seed, &["migrate"], None);
    run(
        &seed,
        &[
            "admin",
            "create-user",
            "--email",
            "root@example.com",
            "--admin",
            "--password-stdin",
        ],
        Some(&format!("{PASSWORD}\n")),
    );
    assert!(jwt_key.is_file(), "the seed run made the signing key");

    let mut replicas = ["a", "b"].map(|name| {
        let port = free_port();
        let config = write_config(
            tmp.path(),
            name,
            port,
            &db_url,
            &valkey.url(),
            &jwt_key,
            &sealing_key,
            &public_url,
        );
        Replica {
            name,
            port,
            log: tmp.path().join(format!("{name}.log")),
            config,
            child: None,
        }
    });
    for replica in &mut replicas {
        replica.start();
    }
    for replica in &mut replicas {
        replica.wait_ready().await;
    }
    let (a, b) = (replicas[0].base(), replicas[1].base());
    let mut evidence = Vec::new();

    // Sign-in on one replica, the token works on the other.
    let root = login(&a, "root@example.com").await;
    let (status, me) = call(&b, reqwest::Method::GET, "/v1/me", Some(&root), None).await;
    assert_eq!(
        (status, me["email"].as_str()),
        (200, Some("root@example.com")),
        "{me}"
    );
    evidence.push("token from A accepted by B".to_owned());

    // A flag set on A applies on B within a second (B polls the database only every 60 s).
    let (status, view) = call(
        &a,
        reqwest::Method::PUT,
        "/admin/flags/auth.signup.mode/override",
        Some(&root),
        Some(json!({"value": "open", "note": "cluster test"})),
    )
    .await;
    assert_eq!(status, 200, "{view}");
    let took = within("flag change on B", Duration::from_secs(1), || async {
        let (_, config) = call(&b, reqwest::Method::GET, "/auth/config", None, None).await;
        config["signup_mode"] == "open"
    })
    .await;
    evidence.push(format!(
        "flag auth.signup.mode set on A, seen on B after {took:?}"
    ));

    // Sign-up on B, sign-in on A.
    let body = json!({"email": "asha@example.com", "password": PASSWORD, "token_delivery": "body"});
    let (status, signed) = call(&b, reqwest::Method::POST, "/auth/signup", None, Some(body)).await;
    assert_eq!(status, 201, "{signed}");
    let asha = login(&a, "asha@example.com").await;
    evidence.push("signed up on B, logged in on A".to_owned());

    // Logging out on A refuses the access token on B at once.
    let session = {
        let body =
            json!({"email": "asha@example.com", "password": PASSWORD, "token_delivery": "body"});
        let (_, t) = call(&a, reqwest::Method::POST, "/auth/login", None, Some(body)).await;
        t
    };
    let token = session["access_token"].as_str().unwrap().to_owned();
    assert_eq!(
        call(&b, reqwest::Method::GET, "/v1/me", Some(&token), None)
            .await
            .0,
        200
    );
    let body = json!({"refresh_token": session["refresh_token"], "token_delivery": "body"});
    let (status, _) = call(&a, reqwest::Method::POST, "/auth/logout", None, Some(body)).await;
    assert_eq!(status, 204);
    let took = within("logout seen on B", Duration::from_secs(1), || async {
        call(&b, reqwest::Method::GET, "/v1/me", Some(&token), None)
            .await
            .0
            == 401
    })
    .await;
    evidence.push(format!("logout on A, token refused on B after {took:?}"));

    // A key made on B works on A; revoked on A, B refuses it at once (its cache would keep it 5 s).
    let (status, key) = call(
        &b,
        reqwest::Method::POST,
        "/v1/me/api-keys",
        Some(&asha),
        Some(json!({"name": "cluster"})),
    )
    .await;
    assert_eq!(status, 201, "{key}");
    let secret = key["key"].as_str().unwrap().to_owned();
    let key_id = key["id"].as_str().unwrap().to_owned();
    assert_eq!(
        call(&a, reqwest::Method::GET, "/v1/models", Some(&secret), None)
            .await
            .0,
        200
    );
    assert_eq!(
        call(&b, reqwest::Method::GET, "/v1/models", Some(&secret), None)
            .await
            .0,
        200
    );
    let (status, _) = call(
        &a,
        reqwest::Method::DELETE,
        &format!("/v1/me/api-keys/{key_id}"),
        Some(&asha),
        None,
    )
    .await;
    assert_eq!(status, 204);
    let took = within(
        "key revocation seen on B",
        Duration::from_secs(1),
        || async {
            call(&b, reqwest::Method::GET, "/v1/models", Some(&secret), None)
                .await
                .0
                == 401
        },
    )
    .await;
    evidence.push(format!(
        "key made on B, used on A, revoked on A, refused on B after {took:?}"
    ));

    // One rate limit for both: a plan of 3 requests a minute, used alternately.
    let plan = json!({
        "name": "tiny", "display_name": "Tiny", "rpm": 3, "tokens_per_day": 1_000_000,
        "concurrent_streams": 4, "max_context": 4096, "max_output_tokens": 256
    });
    let (status, made) = call(
        &a,
        reqwest::Method::POST,
        "/admin/plans",
        Some(&root),
        Some(plan),
    )
    .await;
    assert_eq!(status, 201, "{made}");
    run(
        &replicas[1].config,
        &[
            "admin",
            "create-user",
            "--email",
            "ravi@example.com",
            "--plan",
            "tiny",
            "--password-stdin",
        ],
        Some(&format!("{PASSWORD}\n")),
    );
    let ravi = login(&b, "ravi@example.com").await;
    let (status, key) = call(
        &a,
        reqwest::Method::POST,
        "/v1/me/api-keys",
        Some(&ravi),
        Some(json!({"name": "limits"})),
    )
    .await;
    assert_eq!(status, 201, "{key}");
    let limited = key["key"].as_str().unwrap().to_owned();
    let statuses = [
        chat(&a, &limited).await,
        chat(&b, &limited).await,
        chat(&a, &limited).await,
        chat(&b, &limited).await,
        chat(&a, &limited).await,
    ];
    assert_eq!(
        statuses,
        [200, 200, 200, 429, 429],
        "rpm 3 over both replicas"
    );
    evidence.push(format!("rpm 3 alternating A,B,A,B,A: {statuses:?}"));

    // `doctor` sees both replicas and that they share their keys.
    let output = server()
        .arg("--config")
        .arg(&replicas[0].config)
        .args(["doctor", "--json"])
        .args([
            "--skip",
            "llama-server",
            "--skip",
            "listener",
            "--skip",
            "exposure",
        ])
        .args([
            "--skip",
            "public-url",
            "--skip",
            "sse",
            "--skip",
            "smtp",
            "--skip",
            "memory",
        ])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let valkey: Vec<&Value> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["check"] == "valkey")
        .collect();
    assert!(
        valkey.iter().all(|c| c["status"] == "ok")
            && valkey[0]["detail"]
                .as_str()
                .unwrap()
                .contains("2 replica(s) running: a, b"),
        "{report}"
    );
    evidence.push(format!("doctor: {}", valkey[0]["detail"].as_str().unwrap()));

    // Background jobs run on exactly one replica; when it dies, the other takes over.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let (a_log, b_log) = (replicas[0].log(), replicas[1].log());
    let runs = [
        job_runs(&a_log, "files_sweep"),
        job_runs(&b_log, "files_sweep"),
    ];
    let leaders: Vec<usize> = (0..2).filter(|&i| runs[i].0).collect();
    assert_eq!(leaders.len(), 1, "exactly one leader: {runs:?}");
    let leader = leaders[0];
    let follower = 1 - leader;
    assert!(runs[leader].1 >= 2, "the leader ran the sweep: {runs:?}");
    assert_eq!(runs[follower].1, 0, "the other never ran it: {runs:?}");
    let mut db = sqlx::PgConnection::connect(&db_url).await.unwrap();
    let holder: String =
        sqlx::query_scalar("SELECT holder FROM leader_leases WHERE name = 'files_sweep'")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert!(
        holder.starts_with(&format!("{}-", replicas[leader].name)),
        "{holder}"
    );
    evidence.push(format!(
        "files_sweep: {} led and ran it {} times, {} ran it 0 times; lease holder {holder}",
        replicas[leader].name, runs[leader].1, replicas[follower].name
    ));
    let leader_name = replicas[leader].name;
    replicas[leader].kill();
    let took = within("takeover", Duration::from_secs(10), || {
        let log = replicas[follower].log();
        async move { job_runs(&log, "files_sweep").1 > 0 }
    })
    .await;
    let holder: String =
        sqlx::query_scalar("SELECT holder FROM leader_leases WHERE name = 'files_sweep'")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert!(
        holder.starts_with(&format!("{}-", replicas[follower].name)),
        "{holder}"
    );
    evidence.push(format!(
        "{leader_name} killed: {} took files_sweep over and ran it after {took:?}",
        replicas[follower].name
    ));
    db.close().await.unwrap();

    for line in &evidence {
        println!("cluster evidence: {line}");
    }
    for replica in &mut replicas {
        replica.kill();
    }
    drop(valkey);
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE {db_name} WITH (FORCE)"
    )))
    .execute(&mut admin_conn)
    .await
    .unwrap();
    admin_conn.close().await.unwrap();
}
