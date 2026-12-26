//! Checks on this machine: config, files, database, `llama-server`, model files and checksums,
//! memory, disk and the listener. None of them writes anything.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use manthan_backends::{ModelFileError, resolve_model_path};
use manthan_config::{
    BindAddr, ClientIpHeader, Config, DatabaseConfig, Loaded, MailerKind, Secret,
};
use manthan_db::{Database, ModelRow, ModelSource, NewModel};
use manthan_flags::{
    EvalContext, FlagService, FlagServiceOptions, FlagsExt as _, ModelFlagDefaults,
    models_from_config,
};
use manthan_protocol::manthan::admin::{BackendKind, LoadMode};
use manthan_protocol::time::{Clock as _, SystemClock};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use super::{DoctorOptions, Report};

const MIB: u64 = 1024 * 1024;

/// A model as `serve` would see it after the `[[models]]` sync, with its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    /// Public name.
    pub name: String,
    /// Backend.
    pub backend: BackendKind,
    /// `chat`, `embeddings`, ...
    pub capabilities: Vec<String>,
    /// Every file with its expected SHA-256: all shards of a split model, then the projector.
    pub files: Vec<(String, Option<String>)>,
    /// Estimated memory when loaded.
    pub memory_estimate_mb: u32,
    /// Effective load mode (flags applied when they could be read).
    pub load_mode: LoadMode,
    /// Effective `enabled`.
    pub enabled: bool,
}

impl ModelInfo {
    fn files(
        path: Option<&String>,
        sha: Option<&String>,
        shards: &[manthan_db::ModelShard],
        mmproj: (Option<&String>, Option<&String>),
    ) -> Vec<(String, Option<String>)> {
        let mut files: Vec<(String, Option<String>)> = if shards.is_empty() {
            path.map(|p| (p.clone(), sha.cloned()))
                .into_iter()
                .collect()
        } else {
            shards
                .iter()
                .map(|s| (s.path.clone(), Some(s.sha256.clone())))
                .collect()
        };
        if let Some(p) = mmproj.0 {
            files.push((p.clone(), mmproj.1.cloned()));
        }
        files
    }

    fn from_new(m: &NewModel) -> Self {
        Self {
            name: m.name.clone(),
            backend: m.backend,
            capabilities: m.capabilities.clone(),
            files: Self::files(
                m.path.as_ref(),
                m.sha256.as_ref(),
                &m.settings.shards,
                (m.mmproj_path.as_ref(), m.mmproj_sha256.as_ref()),
            ),
            memory_estimate_mb: m.memory_estimate_mb,
            load_mode: m.load_mode,
            enabled: m.enabled,
        }
    }

    fn from_row(m: &ModelRow) -> Self {
        Self {
            name: m.name.clone(),
            backend: m.backend,
            capabilities: m.capabilities.clone(),
            files: Self::files(
                m.path.as_ref(),
                m.sha256.as_ref(),
                &m.settings.shards,
                (m.mmproj_path.as_ref(), m.mmproj_sha256.as_ref()),
            ),
            memory_estimate_mb: m.memory_estimate_mb,
            load_mode: m.load_mode,
            enabled: m.enabled,
        }
    }

    /// Runs as a local `llama-server` sidecar, so it has files and takes memory here.
    fn is_local(&self) -> bool {
        matches!(self.backend, BackendKind::LlamaServer | BackendKind::Mock)
    }
}

/// What several checks share: the read-only database, flags and the model list.
pub struct State {
    db: Option<Database>,
    flags: Option<Arc<FlagService>>,
    /// The models `serve` would run.
    pub models: Vec<ModelInfo>,
}

impl State {
    /// Opens the database read-only and reads models and flags. Reports under `database` when
    /// `check` is set.
    pub async fn open(
        report: &mut Report,
        loaded: &Loaded,
        env: &BTreeMap<String, String>,
        check: bool,
    ) -> Self {
        let config = &loaded.config;
        let (new, _) = models_from_config(config, SystemClock.now());
        let mut models: Vec<ModelInfo> = new.iter().map(ModelInfo::from_new).collect();
        let mut state = Self {
            db: None,
            flags: None,
            models: Vec::new(),
        };
        if !check {
            state.models = models;
            return state;
        }
        let db = match open_read_only(&config.database).await {
            Ok(db) => db,
            Err(e) => {
                report.fail(
                    "database",
                    format!(
                        "{} cannot be opened read-only: {e}",
                        describe_db(&config.database)
                    ),
                    "run `manthan-server migrate` to create it, or fix database.url",
                );
                state.models = models;
                return state;
            }
        };
        let current = migrations(report, &db, config).await;
        if current {
            let mut defaults: Vec<ModelFlagDefaults> =
                config.models.iter().map(ModelFlagDefaults::from).collect();
            match db.repos().models.list(false).await {
                Ok(rows) => {
                    for row in rows.iter().filter(|r| r.source != ModelSource::Config) {
                        defaults.push(ModelFlagDefaults::from(row));
                        models.push(ModelInfo::from_row(row));
                    }
                }
                Err(e) => report.warn(
                    "database",
                    format!("models table: {e}; using [[models]] only"),
                    "run `manthan-server migrate`",
                ),
            }
            let mut options = FlagServiceOptions::new(loaded, env.clone(), defaults);
            options.poll_interval = Duration::ZERO;
            match FlagService::start(db.repos().flags.clone(), options).await {
                Ok(flags) => {
                    let ctx = EvalContext::default();
                    for m in &mut models {
                        m.enabled = flags.model_enabled(&m.name, &ctx);
                        m.load_mode = flags.model_load_mode(&m.name, &ctx);
                    }
                    state.flags = Some(flags);
                }
                Err(e) => report.fail(
                    "config",
                    format!("flags: {e}"),
                    "fix the [flags] table or the MANTHAN_FLAG_* variable it names",
                ),
            }
        }
        state.db = Some(db);
        state.models = models;
        state
    }

    /// `models.memory_budget_mb`, when the flags could be read.
    fn memory_budget_mb(&self) -> Option<u32> {
        let flags = self.flags.as_ref()?;
        Some(flags.models_memory_budget_mb(&EvalContext::default()))
    }

    /// `models.catalog.min_free_disk_mb`, when the flags could be read.
    fn min_free_disk_mb(&self) -> Option<u32> {
        let flags = self.flags.as_ref()?;
        Some(flags.models_catalog_min_free_disk_mb(&EvalContext::default()))
    }

    /// Closes the database.
    pub async fn close(self) {
        if let Some(db) = self.db {
            db.close().await;
        }
    }
}

/// `database.url` made read-only: SQLite `mode=ro` (no file is created, no mode is changed, no
/// WAL switch); Postgres sessions default to read-only transactions.
#[must_use]
pub fn read_only_url(url: &str) -> String {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let mut params: Vec<&str> = query.split('&').filter(|p| !p.is_empty()).collect();
    if url.starts_with("sqlite:") {
        if base.ends_with(":memory:") {
            return url.to_owned();
        }
        params.retain(|p| !p.starts_with("mode="));
        params.push("mode=ro");
    } else if url.starts_with("postgres:") || url.starts_with("postgresql:") {
        params.retain(|p| !p.starts_with("options="));
        params.push("options=-c%20default_transaction_read_only%3Don");
    }
    format!("{base}?{}", params.join("&"))
}

async fn open_read_only(config: &DatabaseConfig) -> Result<Database, manthan_db::DbError> {
    let mut config = config.clone();
    config.url = Secret::new(read_only_url(config.url.expose()));
    config.max_connections = 1;
    Database::connect(&config).await
}

/// The SQLite file, or just the kind: a Postgres URL may hold a password.
fn describe_db(config: &DatabaseConfig) -> String {
    let url = config.url.expose();
    url.strip_prefix("sqlite:").map_or_else(
        || "the Postgres database".to_owned(),
        |rest| {
            let path = rest.trim_start_matches("//");
            let path = path.split_once('?').map_or(path, |(p, _)| p);
            format!("sqlite {path}")
        },
    )
}

/// Reports the migration state; true when the schema is current.
async fn migrations(report: &mut Report, db: &Database, config: &Config) -> bool {
    let what = describe_db(&config.database);
    match db.pending_migrations().await {
        Ok(p) if p.is_empty() => {
            report.ok(
                "database",
                format!("{what}: reachable (read-only), migrations current"),
            );
            true
        }
        Ok(p) if config.database.auto_migrate => {
            report.warn(
                "database",
                format!("{what}: {} pending migration(s): {}", p.len(), p.join(", ")),
                "serve applies them at start (database.auto_migrate = true); back up first",
            );
            false
        }
        Ok(p) => {
            report.fail(
                "database",
                format!("{what}: {} pending migration(s): {}", p.len(), p.join(", ")),
                "back up, then run `manthan-server migrate`",
            );
            false
        }
        Err(e) => {
            report.fail(
                "database",
                format!("{what}: {e}"),
                "the schema has a failed or unknown migration: use the matching build or restore \
                 a backup",
            );
            false
        }
    }
}

/// The file, the warnings of the loader, and settings that only matter together.
pub fn config(report: &mut Report, loaded: &Loaded) {
    let config = &loaded.config;
    let cwd = std::env::current_dir().map_or_else(|_| "?".to_owned(), |d| d.display().to_string());
    let note = if config.data.dir.is_relative() || config.backends.models_dir.is_relative() {
        format!(" (relative paths are under {cwd})")
    } else {
        String::new()
    };
    if loaded.file.is_file() {
        report.ok("config", format!("{} loaded{note}", loaded.file.display()));
    } else {
        report.warn(
            "config",
            format!(
                "{} does not exist: defaults and env only{note}",
                loaded.file.display()
            ),
            "pass --config <file> before the subcommand",
        );
    }
    if loaded.file.is_file() {
        writable_config(report, &loaded.file);
    }
    for warning in &loaded.warnings {
        report.warn("config", warning.to_string(), "see docs/specs/config.md");
    }
    client_ip(report, config);
    let tunnel = config.exposure.provider.is_tunnel();
    if config.exposure.public_url.is_empty() && tunnel {
        report.fail(
            "config",
            "exposure.public_url is empty with a tunnel provider",
            "set exposure.public_url to the tunnel's https URL",
        );
    }
    let sealing = config.secrets.sealing_key.is_some() || config.secrets.sealing_key_file.is_some();
    if !sealing && !config.auth.identity_providers.is_empty() {
        report.warn(
            "config",
            "auth.identity_providers is set but secrets.sealing_key is not: provider sign-in \
             cannot start",
            "make a key with `openssl rand -base64 32` and set secrets.sealing_key_file",
        );
    }
    if tunnel && matches!(config.email.mailer, MailerKind::Log) {
        report.warn(
            "config",
            "email.mailer = log with a tunnel provider: nobody gets mail",
            "configure [email.smtp], or hand out links from data/mail.log yourself",
        );
    }
}

/// T-LOCAL-02: a config file other users can write lets them change the server.
fn writable_config(report: &mut Report, file: &Path) {
    if !manthan_os::fs::others_can_write(file).unwrap_or(false) {
        return;
    }
    let detail = manthan_os::fs::access(file)
        .map(|a| a.detail)
        .unwrap_or_default();
    report.warn(
        "config",
        format!("{} has {detail}: other users can change it", file.display()),
        manthan_os::fs::fix_command(file, false),
    );
}

/// T-NET-03: where the client IP comes from, and who may set it.
fn client_ip(report: &mut Report, config: &Config) {
    let header = match config.client_ip_header() {
        ClientIpHeader::None | ClientIpHeader::Auto => {
            report.ok(
                "config",
                "client IP: the peer address (no forwarding header)",
            );
            return;
        }
        ClientIpHeader::XForwardedFor => "x-forwarded-for (rightmost untrusted entry)",
        ClientIpHeader::CfConnectingIp => "cf-connecting-ip",
    };
    let from = if matches!(config.server.bind, BindAddr::Unix(_)) {
        "requests on the Unix socket"
    } else if config.server.proxy_secret_file.is_some() {
        "requests carrying x-manthan-proxy-secret"
    } else if config.server.trust_loopback_proxy {
        "any loopback peer (server.trust_loopback_proxy)"
    } else {
        "nobody: serve refuses to start"
    };
    let text = format!("client IP: {header}, believed from {from}");
    if config.server.trust_loopback_proxy && matches!(config.server.bind, BindAddr::Tcp(_)) {
        report.warn(
            "config",
            format!("{text}; any local process can set its client IP"),
            "bind to unix:<path> or set server.proxy_secret_file",
        );
    } else {
        report.ok("config", text);
    }
}

/// T-LOCAL-01: the user the server runs as. A login user (not a dedicated service account)
/// shares the boundary with every app that user runs, which matters once the server is exposed.
#[must_use]
pub fn is_login_uid(uid: u32) -> bool {
    // Login accounts start at 501 on macOS and at 1000 (UID_MIN) on Linux and the BSDs.
    let first = if cfg!(target_os = "macos") { 501 } else { 1000 };
    uid >= first && uid != 65534
}

/// Whether `uid` is a login user, given the text of `/etc/passwd` when it can be read. An
/// account whose shell is `nologin` or `false` (a container's or a service account's user)
/// cannot log in, whatever its uid; an account not in the file (macOS keeps people in its
/// directory service) falls back to [`is_login_uid`].
#[must_use]
pub fn is_login_user(uid: u32, passwd: Option<&str>) -> bool {
    let shell = passwd.and_then(|text| {
        text.lines().find_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            (fields.len() >= 7 && fields[2].parse::<u32>().ok() == Some(uid))
                .then(|| fields[6].trim())
        })
    });
    match shell {
        Some(shell) => {
            let program = shell.rsplit('/').next().unwrap_or(shell);
            !matches!(program, "nologin" | "false" | "") && is_login_uid(uid)
        }
        None => is_login_uid(uid),
    }
}

#[cfg(unix)]
fn service_user(report: &mut Report, config: &Config, env: &BTreeMap<String, String>) {
    use std::os::unix::fs::MetadataExt as _;
    let uid = rustix::process::getuid().as_raw();
    let name = env
        .get("USER")
        .or_else(|| env.get("LOGNAME"))
        .map_or("?", String::as_str);
    let owner = std::fs::metadata(&config.data.dir).ok().map(|m| m.uid());
    let text = match owner {
        Some(owner) => format!("running as {name} (uid {uid}), data.dir owned by uid {owner}"),
        None => format!("running as {name} (uid {uid})"),
    };
    if owner.is_some_and(|o| o != uid) {
        report.warn(
            "files",
            format!("{text}: not the user that owns data.dir"),
            "run doctor as the user the server runs as",
        );
    } else if config.exposure.provider != manthan_config::ExposureProvider::None
        && is_login_user(uid, std::fs::read_to_string("/etc/passwd").ok().as_deref())
    {
        report.warn(
            "files",
            format!("{text}: a login user, and the server is exposed"),
            "every app this user runs can read data.dir; run the server as a dedicated service \
             user without a login shell (docs/ops/hosting.md)",
        );
    } else {
        report.ok("files", text);
    }
}

#[cfg(not(unix))]
fn service_user(report: &mut Report, _config: &Config, env: &BTreeMap<String, String>) {
    let name = env.get("USERNAME").map_or("?", String::as_str);
    report.ok("files", format!("running as {name}"));
}

/// `data.dir` 0700; the database, JWT key and `mail.log` 0600, or owner-only ACLs on Windows.
pub fn files(report: &mut Report, config: &Config, env: &BTreeMap<String, String>) {
    service_user(report, config, env);
    let dir = &config.data.dir;
    if !dir.is_dir() {
        report.warn(
            "files",
            format!("data.dir {} is missing", dir.display()),
            "`manthan-server serve` or `migrate` creates it private (mode 700, or an owner-only \
             ACL on Windows)",
        );
        return;
    }
    let mut private: Vec<PathBuf> = vec![config.jwt_key_file(), dir.join("mail.log")];
    // Keys and secrets read from files: the sealing key and the providers' secrets.
    private.extend(config.secrets.sealing_key_file.iter().cloned());
    for p in config.auth.identity_providers.values() {
        private.extend(p.client_secret_file.iter().cloned());
        private.extend(p.bind_password_file.iter().cloned());
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        private.extend(entries.flatten().map(|e| e.path()).filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(".db") || n.contains(".sqlite"))
        }));
    }
    private.retain(|p| p.exists());
    modes(report, dir, &private);
}

/// Unix: `data.dir` exactly 0700 and the files without group or other bits. Windows: owner-only
/// ACLs (the current user, SYSTEM and Administrators).
fn modes(report: &mut Report, dir: &Path, private: &[PathBuf]) {
    let dir_ok = match manthan_os::fs::access(dir) {
        Ok(access) if !access.private || !exact_dir_mode(dir) => {
            report.fail(
                "files",
                format!(
                    "data.dir {} has {}, expected {}",
                    dir.display(),
                    access.detail,
                    if cfg!(unix) {
                        "700"
                    } else {
                        "an owner-only ACL"
                    }
                ),
                manthan_os::fs::fix_command(dir, true),
            );
            false
        }
        Ok(_) => true,
        Err(_) => false,
    };
    let mut bad = false;
    for file in private {
        match manthan_os::fs::access(file) {
            Ok(access) if !access.private => {
                bad = true;
                report.fail(
                    "files",
                    format!(
                        "{} has {}, expected {}",
                        file.display(),
                        access.detail,
                        if cfg!(unix) {
                            "600"
                        } else {
                            "an owner-only ACL"
                        }
                    ),
                    manthan_os::fs::fix_command(file, false),
                );
            }
            _ => {}
        }
    }
    if !bad && dir_ok {
        let text = if cfg!(unix) {
            format!(
                "data.dir {} is 700, {} private file(s) are 600",
                dir.display(),
                private.len()
            )
        } else {
            format!(
                "data.dir {} and {} private file(s) have owner-only ACLs",
                dir.display(),
                private.len()
            )
        };
        report.ok("files", text);
    }
}

/// Unix: the directory is exactly 0700 (0500 would break the server). Elsewhere: true.
fn exact_dir_mode(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(dir).is_ok_and(|m| m.permissions().mode() & 0o777 == 0o700)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        true
    }
}

/// Resolves a binary name through `PATH`, as the sidecar manager does.
pub fn which(binary: &Path, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    if binary.components().count() > 1 {
        return binary.is_file().then(|| binary.to_path_buf());
    }
    let paths = env
        .get("PATH")
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"))?;
    std::env::split_paths(&paths).find_map(|dir| {
        let plain = dir.join(binary);
        if plain.is_file() {
            return Some(plain);
        }
        let exe = dir
            .join(binary)
            .with_extension(std::env::consts::EXE_EXTENSION);
        (!std::env::consts::EXE_EXTENSION.is_empty() && exe.is_file()).then_some(exe)
    })
}

/// Runs a program with a timeout and returns its exit success and stdout plus stderr.
pub async fn run_program(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, String), String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(timeout, command.output()).await {
        Err(_) => Err(format!("timed out after {}s", timeout.as_secs())),
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            Ok((out.status.success(), text))
        }
    }
}

/// The `version: ...` line of `llama-server --version`.
#[must_use]
pub fn llama_version(output: &str) -> Option<&str> {
    output
        .lines()
        .find_map(|l| l.trim().strip_prefix("version:"))
        .map(str::trim)
}

/// `llama-server` found, and its version.
pub async fn llama_server(
    report: &mut Report,
    loaded: &Loaded,
    state: &State,
    options: &DoctorOptions,
    env: &BTreeMap<String, String>,
) {
    if !state
        .models
        .iter()
        .any(|m| m.backend == BackendKind::LlamaServer)
    {
        report.skip("llama-server", "no llama_server models");
        return;
    }
    let binary = &loaded.config.backends.llama_server.binary;
    if !binary.is_absolute() {
        // T-SIDE-07: whoever can put a file earlier in PATH picks the binary.
        report.warn(
            "llama-server",
            format!(
                "backends.llama_server.binary = {} is looked up in PATH",
                binary.display()
            ),
            "set an absolute path, e.g. the output of `command -v llama-server`",
        );
    }
    let Some(path) = which(binary, env) else {
        report.fail(
            "llama-server",
            format!("{} not found", binary.display()),
            "install llama.cpp (scripts/setup-mac.sh on macOS) or set \
             backends.llama_server.binary",
        );
        return;
    };
    match run_program(&path, &["--version"], options.timeout).await {
        Ok((true, out)) => match llama_version(&out) {
            Some(v) => report.ok("llama-server", format!("{}: {v}", path.display())),
            None => report.warn(
                "llama-server",
                format!("{}: printed no version line", path.display()),
                "check that backends.llama_server.binary is llama.cpp's llama-server",
            ),
        },
        Ok((false, _)) => report.fail(
            "llama-server",
            format!("{} --version failed", path.display()),
            "reinstall llama.cpp; run it by hand to see the error",
        ),
        Err(e) => report.fail(
            "llama-server",
            format!("{} --version: {e}", path.display()),
            "reinstall llama.cpp; run it by hand to see the error",
        ),
    }
}

/// Every file of every local model is present inside `models_dir`.
pub fn model_files(report: &mut Report, loaded: &Loaded, state: &State) {
    let dir = &loaded.config.backends.models_dir;
    let local: Vec<_> = state
        .models
        .iter()
        .filter(|m| !m.files.is_empty())
        .collect();
    if local.is_empty() {
        report.skip("models", "no models with files");
        return;
    }
    if !dir.is_dir() {
        report.fail(
            "models",
            format!("backends.models_dir {} is missing", dir.display()),
            "create it and put the model files there, or fix backends.models_dir",
        );
        return;
    }
    for model in local {
        let mut size = 0;
        let mut missing = Vec::new();
        for (file, _) in &model.files {
            match resolve_model_path(dir, file) {
                Ok(path) => size += std::fs::metadata(path).map_or(0, |m| m.len()),
                Err(e) => missing.push(format!("{file} ({e})")),
            }
        }
        let name = &model.name;
        if missing.is_empty() {
            report.ok(
                "models",
                format!(
                    "{name}: {} file(s), {:.2} GiB",
                    model.files.len(),
                    gib(size)
                ),
            );
        } else {
            let detail = format!("{name}: {}", missing.join(", "));
            let hint = "download it (`manthan-server models install`) or fix the path under \
                        backends.models_dir";
            if model.enabled {
                report.fail("models", detail, hint);
            } else {
                report.warn("models", format!("{detail} (model disabled)"), hint);
            }
        }
        if model.files.iter().any(|(_, sha)| sha.is_none()) {
            report.warn(
                "models",
                format!("{name}: a file has no sha256, so its content is not verified"),
                "add sha256 (`shasum -a 256 <file>`) to the model",
            );
        }
    }
}

#[allow(clippy::cast_precision_loss)] // display only
fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

/// SHA-256 of a file, lowercase hex. Blocking.
///
/// # Errors
/// The file cannot be read.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::fmt::Write as _;
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(hasher.finalize().iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    }))
}

/// Every file with a configured SHA-256 hashes to it (all shards of a split model).
pub async fn checksums(report: &mut Report, loaded: &Loaded, state: &State) {
    let dir = loaded.config.backends.models_dir.clone();
    let mut any = false;
    for model in &state.models {
        let files: Vec<_> = model
            .files
            .iter()
            .filter_map(|(f, sha)| sha.as_ref().map(|s| (f.clone(), s.trim().to_lowercase())))
            .collect();
        if files.is_empty() {
            continue;
        }
        any = true;
        let started = Instant::now();
        let dir = dir.clone();
        let checked = tokio::task::spawn_blocking(move || {
            files
                .into_iter()
                .map(|(file, expected)| {
                    let outcome = match resolve_model_path(&dir, &file) {
                        Err(e) => Err(e.to_string()),
                        Ok(path) => match sha256_file(&path) {
                            Ok(actual) if actual == expected => Ok(()),
                            Ok(_) => Err(ModelFileError::ChecksumMismatch.to_string()),
                            Err(e) => Err(e.to_string()),
                        },
                    };
                    (file, outcome)
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let bad: Vec<String> = checked
            .iter()
            .filter_map(|(f, r)| r.as_ref().err().map(|e| format!("{f}: {e}")))
            .collect();
        if bad.is_empty() {
            report.ok(
                "checksums",
                format!(
                    "{}: {} file(s) match sha256 ({:.1}s)",
                    model.name,
                    checked.len(),
                    started.elapsed().as_secs_f64()
                ),
            );
        } else {
            report.fail(
                "checksums",
                format!("{}: {}", model.name, bad.join("; ")),
                "re-download the file, or update sha256 if you replaced it on purpose",
            );
        }
    }
    if !any {
        report.skip("checksums", "no model file has a sha256");
    }
}

/// The loaded models fit `models.memory_budget_mb`, and the budget fits this machine.
pub async fn memory(report: &mut Report, state: &State, options: &DoctorOptions) {
    let Some(budget) = state.memory_budget_mb() else {
        report.skip(
            "memory",
            "needs the flag values, which need a current database",
        );
        return;
    };
    let local: Vec<_> = state
        .models
        .iter()
        .filter(|m| m.enabled && m.is_local())
        .collect();
    let always: u64 = local
        .iter()
        .filter(|m| m.load_mode == LoadMode::Always)
        .map(|m| u64::from(m.memory_estimate_mb))
        .sum();
    let budget64 = u64::from(budget);
    let hint = "raise models.memory_budget_mb, lower ctx_size, set memory_estimate_mb, or use a \
                smaller quantization";
    let mut fits = true;
    if always > budget64 {
        fits = false;
        report.fail(
            "memory",
            format!("always-loaded models need ~{always} MiB, budget is {budget} MiB"),
            hint,
        );
    }
    for m in local.iter().filter(|m| m.load_mode == LoadMode::OnDemand) {
        if always + u64::from(m.memory_estimate_mb) > budget64 {
            fits = false;
            report.fail(
                "memory",
                format!(
                    "{} (~{} MiB) cannot load next to the always-loaded models (~{always} MiB) \
                     within {budget} MiB",
                    m.name, m.memory_estimate_mb
                ),
                hint,
            );
        }
    }
    let ram = total_memory_mb(options.timeout).await;
    if fits {
        let largest = local
            .iter()
            .filter(|m| m.load_mode == LoadMode::OnDemand)
            .max_by_key(|m| m.memory_estimate_mb)
            .map_or_else(String::new, |m| {
                format!(
                    " + largest on-demand ~{} MiB ({})",
                    m.memory_estimate_mb, m.name
                )
            });
        let ram_text = ram.map_or_else(String::new, |r| format!("; RAM {r} MiB"));
        report.ok(
            "memory",
            format!(
                "always-loaded ~{always} MiB{largest} within models.memory_budget_mb = \
                 {budget}{ram_text}"
            ),
        );
    }
    if let Some(ram) = ram {
        // Leave a quarter of the machine to the OS, the server and the KV cache growth.
        if budget64 * 4 > ram * 3 {
            report.warn(
                "memory",
                format!("models.memory_budget_mb = {budget} is over 75% of RAM ({ram} MiB)"),
                "lower models.memory_budget_mb so the OS keeps room",
            );
        }
    }
}

/// Physical memory in MiB, where this OS tells it without a privileged call. Only macOS needs a
/// program (`sysctl`) and so the `await`.
#[cfg_attr(not(target_os = "macos"), allow(clippy::unused_async))]
async fn total_memory_mb(timeout: Duration) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let (ok, out) = run_program(
            Path::new("/usr/sbin/sysctl"),
            &["-n", "hw.memsize"],
            timeout,
        )
        .await
        .ok()?;
        if !ok {
            return None;
        }
        out.trim().parse::<u64>().ok().map(|b| b / MIB)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = timeout;
        manthan_os::sys::total_memory().map(|b| b / MIB)
    }
}

/// Free space where models and data live.
pub fn disk(report: &mut Report, loaded: &Loaded, state: &State) {
    let config = &loaded.config;
    let min = state.min_free_disk_mb();
    for (what, dir) in [
        ("backends.models_dir", &config.backends.models_dir),
        ("data.dir", &config.data.dir),
    ] {
        let probe = nearest_existing(dir);
        let Some(free) = free_bytes(&probe) else {
            report.skip(
                "disk",
                format!("{what}: free space is not measured on this OS"),
            );
            continue;
        };
        let free_mb = free / MIB;
        let text = format!("{what} {}: {:.1} GiB free", dir.display(), gib(free));
        let floor = if what == "data.dir" {
            Some(1024)
        } else {
            min.map(u64::from)
        };
        match floor {
            Some(floor) if free_mb < floor => report.warn(
                "disk",
                format!("{text}, under {floor} MiB"),
                if what == "data.dir" {
                    "free some space: the database and logs grow here"
                } else {
                    "free some space: catalog downloads stop below models.catalog.min_free_disk_mb"
                },
            ),
            _ => report.ok("disk", text),
        }
    }
}

fn nearest_existing(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|p| !p.as_os_str().is_empty() && p.exists())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

fn free_bytes(path: &Path) -> Option<u64> {
    manthan_os::fs::available_space(path)
}

/// What a local `GET /healthz` found.
#[derive(Debug, PartialEq, Eq)]
pub enum Health {
    /// A Manthan server answered.
    Manthan,
    /// Something answered, but not like Manthan.
    Other(String),
}

/// `GET /healthz` over an open stream, HTTP/1.1 by hand (works for TCP and Unix sockets).
pub async fn probe_healthz<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    host: &str,
    timeout: Duration,
) -> Result<Health, String> {
    let request = format!(
        "GET /healthz HTTP/1.1\r\nHost: {host}\r\nUser-Agent: manthan-server-doctor\r\n\
         Connection: close\r\n\r\n"
    );
    let exchange = async {
        stream.write_all(request.as_bytes()).await?;
        let mut buffer = Vec::new();
        (&mut stream)
            .take(64 * 1024)
            .read_to_end(&mut buffer)
            .await?;
        Ok::<_, std::io::Error>(buffer)
    };
    let bytes = tokio::time::timeout(timeout, exchange)
        .await
        .map_err(|_| format!("no answer in {}s", timeout.as_secs()))?
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.lines().next().unwrap_or_default();
    let manthan_header = head.lines().any(|l| {
        l.to_ascii_lowercase()
            .strip_prefix("x-request-id:")
            .is_some_and(|v| v.trim().starts_with("req_"))
    });
    if status.split_whitespace().nth(1) == Some("200")
        && manthan_header
        && body.contains("\"status\":\"ok\"")
    {
        Ok(Health::Manthan)
    } else {
        Ok(Health::Other(status.to_owned()))
    }
}

/// `server.bind` is free, or a Manthan server is already listening on it.
pub async fn listener(report: &mut Report, loaded: &Loaded, options: &DoctorOptions) {
    let in_use = |report: &mut Report, what: String, health: Result<Health, String>| match health {
        Ok(Health::Manthan) => report.ok(
            "listener",
            format!("{what} is in use by a running Manthan server (/healthz ok)"),
        ),
        Ok(Health::Other(status)) => report.fail(
            "listener",
            format!("{what} is in use by another program (answered `{status}`)"),
            "stop that program or change server.bind",
        ),
        Err(e) => report.fail(
            "listener",
            format!("{what} accepts connections but /healthz did not answer: {e}"),
            "stop that program or change server.bind",
        ),
    };
    match &loaded.config.server.bind {
        BindAddr::Tcp(addr) if addr.port() == 0 => {
            report.skip(
                "listener",
                format!("{addr}: port 0 picks a free port at start"),
            );
        }
        BindAddr::Tcp(addr) => {
            let mut target = *addr;
            if target.ip().is_unspecified() {
                target.set_ip(if addr.is_ipv4() {
                    std::net::Ipv4Addr::LOCALHOST.into()
                } else {
                    std::net::Ipv6Addr::LOCALHOST.into()
                });
            }
            match tokio::time::timeout(options.timeout, tokio::net::TcpStream::connect(target))
                .await
            {
                Ok(Ok(stream)) => {
                    let health = probe_healthz(stream, &target.to_string(), options.timeout).await;
                    in_use(report, addr.to_string(), health);
                }
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    report.ok("listener", format!("{addr} is free (no server is running)"));
                }
                Ok(Err(e)) => report.warn(
                    "listener",
                    format!("{addr}: {e}"),
                    "check server.bind is an address of this machine",
                ),
                Err(_) => report.warn(
                    "listener",
                    format!("{addr}: connect timed out"),
                    "a firewall may drop local connections; check server.bind",
                ),
            }
        }
        BindAddr::Unix(path) => unix_listener(report, path, options, in_use).await,
    }
}

#[cfg(unix)]
async fn unix_listener(
    report: &mut Report,
    path: &Path,
    options: &DoctorOptions,
    in_use: impl Fn(&mut Report, String, Result<Health, String>),
) {
    let what = format!("unix:{}", path.display());
    if !path.exists() {
        report.ok("listener", format!("{what} is free (no server is running)"));
        return;
    }
    match tokio::time::timeout(options.timeout, tokio::net::UnixStream::connect(path)).await {
        Ok(Ok(stream)) => {
            let health = probe_healthz(stream, "localhost", options.timeout).await;
            in_use(report, what, health);
        }
        Ok(Err(_)) => report.warn(
            "listener",
            format!("{what} exists but nothing listens on it (left by an old run)"),
            "serve replaces a stale socket; if it does not, remove the file",
        ),
        Err(_) => report.warn(
            "listener",
            format!("{what}: connect timed out"),
            "check the process that owns the socket",
        ),
    }
}

#[cfg(not(unix))]
#[allow(clippy::unused_async)] // the same signature as on Unix
async fn unix_listener(
    report: &mut Report,
    path: &Path,
    _options: &DoctorOptions,
    _in_use: impl Fn(&mut Report, String, Result<Health, String>),
) {
    report.fail(
        "listener",
        format!(
            "unix:{}: Unix sockets are not supported on this OS",
            path.display()
        ),
        "use a loopback TCP server.bind such as 127.0.0.1:<port>",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_urls_become_read_only() {
        assert_eq!(
            read_only_url("sqlite://data/manthan.db?mode=rwc"),
            "sqlite://data/manthan.db?mode=ro"
        );
        assert_eq!(read_only_url("sqlite:x.db"), "sqlite:x.db?mode=ro");
        assert_eq!(
            read_only_url("sqlite:x.db?foo=1&mode=rw"),
            "sqlite:x.db?foo=1&mode=ro"
        );
        assert_eq!(read_only_url("sqlite::memory:"), "sqlite::memory:");
        assert!(
            read_only_url("postgres://u@h/db?sslmode=require")
                .ends_with("?sslmode=require&options=-c%20default_transaction_read_only%3Don")
        );
    }

    #[test]
    fn the_db_description_hides_postgres_urls() {
        let mut db = DatabaseConfig::default();
        assert_eq!(describe_db(&db), "sqlite data/manthan.db");
        db.url = Secret::new("postgres://u:secret@h/db".to_owned());
        assert!(!describe_db(&db).contains("secret"));
    }

    #[test]
    fn llama_versions_are_read_from_any_line() {
        let out = "0.00.000.059 I srv  llama_server: initializing ...\n\
                   version: 0.5.0 (build 11146, commit 7fe450e19)\nbuilt with AppleClang\n";
        assert_eq!(
            llama_version(out),
            Some("0.5.0 (build 11146, commit 7fe450e19)")
        );
        assert_eq!(llama_version("nothing"), None);
    }

    #[test]
    fn sha256_of_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        std::fs::write(&file, "abc").unwrap();
        assert_eq!(
            sha256_file(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn split_models_list_every_shard_then_the_projector() {
        let shards = vec![
            manthan_db::ModelShard {
                path: "m-00001-of-00002.gguf".into(),
                sha256: "aa".into(),
            },
            manthan_db::ModelShard {
                path: "m-00002-of-00002.gguf".into(),
                sha256: "bb".into(),
            },
        ];
        let path = "m-00001-of-00002.gguf".to_owned();
        let sha = "aa".to_owned();
        let proj = "mmproj.gguf".to_owned();
        let files = ModelInfo::files(Some(&path), Some(&sha), &shards, (Some(&proj), None));
        assert_eq!(
            files,
            vec![
                ("m-00001-of-00002.gguf".into(), Some("aa".into())),
                ("m-00002-of-00002.gguf".into(), Some("bb".into())),
                ("mmproj.gguf".into(), None),
            ]
        );
    }

    #[tokio::test]
    async fn healthz_tells_manthan_from_other_servers() {
        let answer = |reply: &'static str| async move {
            let (client, mut server) = tokio::io::duplex(4096);
            tokio::spawn(async move {
                let mut buf = [0; 1024];
                let _ = server.read(&mut buf).await;
                server.write_all(reply.as_bytes()).await.unwrap();
            });
            probe_healthz(client, "h", Duration::from_secs(5)).await
        };
        let manthan = "HTTP/1.1 200 OK\r\nx-request-id: req_01abc\r\ncontent-length: 15\r\n\r\n\
                       {\"status\":\"ok\"}";
        assert_eq!(answer(manthan).await.unwrap(), Health::Manthan);
        let other = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n";
        assert_eq!(
            answer(other).await.unwrap(),
            Health::Other("HTTP/1.1 404 Not Found".into())
        );
    }
}
