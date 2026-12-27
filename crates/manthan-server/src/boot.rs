//! Building the real services from a loaded configuration: database, models, flags, telemetry
//! sinks, auth, sidecars and router, in the order the specs require.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use manthan_auth::sealer::sealer_from_config;
use manthan_auth::{
    Argon2Hasher, AttemptLimiter, AuthDeps, AuthService, AuthSettings, CaptchaVerifier, JwtService,
    LogMailer, Mailer, SessionRegistry, SignInDeps, SmtpMailer, TurnstileVerifier,
};
use manthan_backends::SidecarManager;
use manthan_cluster::{Cluster, S3FileStore, S3Settings, ValkeyRateLimitStore};
use manthan_config::{Config, FileStoreKind, Loaded, MailerKind};
use manthan_db::{Database, Repos, UsageWriterOptions};
use manthan_flags::{
    EvalContext, FlagService, FlagServiceOptions, FlagsExt as _, ModelFlagDefaults,
    models_from_config,
};
use manthan_gateway::AppState;
use manthan_gateway::client_ip::ClientIpRule;
use manthan_gateway::site::Site;
use manthan_protocol::time::{Clock, SystemClock};
use manthan_router::{MemoryRateLimitStore, QueueRouter, RouterDeps};
use manthan_telemetry::{DbAuditSink, DbUsageSink, Metrics};
use tokio_util::sync::CancellationToken;
use url::Url;

/// Any startup failure, with a message for the operator.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// A message as an [`Error`].
pub fn fail(message: impl Into<String>) -> Error {
    message.into().into()
}

/// Creates `data.dir` private (mode 0700, or an owner-only ACL on Windows) when it is missing.
/// An existing directory is left as it is; `doctor` reports a wrong mode.
///
/// # Errors
/// The directory cannot be created.
pub fn ensure_data_dir(dir: &Path) -> Result<(), Error> {
    if dir.exists() {
        return Ok(());
    }
    manthan_os::fs::create_private_dir_all(dir)
        .map_err(|e| fail(format!("data.dir {}: {e}", dir.display())))?;
    // The umask may have cleared bits of the mode; set it exactly.
    manthan_os::fs::restrict_dir(dir)?;
    Ok(())
}

/// Opens the database. Pending migrations are applied when `migrate` or `database.auto_migrate`
/// is set; otherwise they stop startup.
///
/// # Errors
/// The database cannot be opened, or migrations are pending.
pub async fn open_database(config: &Config, migrate: bool) -> Result<Database, Error> {
    ensure_data_dir(&config.data.dir)?;
    let db = Database::connect(&config.database)
        .await
        .map_err(|e| fail(format!("database: {e}")))?;
    let pending = db.pending_migrations().await?;
    if !pending.is_empty() {
        if migrate || config.database.auto_migrate {
            for name in db.migrate().await? {
                tracing::info!(migration = %name, "applied a migration");
            }
        } else {
            return Err(fail(format!(
                "the database needs {} migration(s) ({}); run `manthan-server migrate` or set \
                 database.auto_migrate = true",
                pending.len(),
                pending.join(", ")
            )));
        }
    }
    Ok(db)
}

/// The effective public URL: `exposure.public_url`, or the loopback bind address.
///
/// # Errors
/// Never for a configuration that loaded: the loader validated it.
pub fn public_url(loaded: &Loaded) -> Result<Url, Error> {
    Ok(Url::parse(loaded.urls.origin())?)
}

/// What every command needs: database, flags, audit, usage and auth. No sidecars, no router.
pub struct Core {
    /// The loaded configuration (boxed: it is large, and every future that holds a `Core` would
    /// carry it).
    pub loaded: Box<Loaded>,
    /// The open database.
    pub db: Database,
    /// Its repositories.
    pub repos: Repos,
    /// Flags.
    pub flags: Arc<FlagService>,
    /// Metrics (installed globally only by `serve`).
    pub metrics: Arc<Metrics>,
    /// Audit log.
    pub audit: Arc<DbAuditSink>,
    /// Usage events.
    pub usage: Arc<DbUsageSink>,
    /// Auth and accounts.
    pub auth: Arc<AuthService>,
    /// The attempt limiter shared by auth and the handlers (and, in cluster mode, the replicas).
    pub attempts: Arc<dyn AttemptLimiter>,
    /// The bytes of uploaded files (`files.store`).
    pub files: Arc<dyn manthan_db::FileStore>,
    /// Valkey and the event channels, in cluster mode while serving.
    pub cluster: Option<Arc<Cluster>>,
    /// Who runs the background jobs: a database lease in cluster mode, always this process
    /// otherwise; it remembers which jobs it leads.
    pub leader: Arc<crate::cluster::TrackingLeader>,
    /// Wall-clock time.
    pub clock: Arc<dyn Clock>,
    /// The effective public URL.
    pub public_url: Url,
}

/// How [`Core::start`] runs.
#[derive(Debug, Clone, Copy, Default)]
pub struct CoreOptions {
    /// Apply pending migrations (the `migrate` command).
    pub migrate: bool,
    /// Watch the flag file and database for changes (`serve`); commands read them once. In
    /// cluster mode this also connects Valkey: commands do without it.
    pub watch_flags: bool,
}

/// The metrics `route` labels: the API routes plus those of the SPA under `ui.base_path`.
#[must_use]
pub fn route_labels(config: &Config) -> Vec<&'static str> {
    let base = config.ui.base_path.trim_end_matches('/');
    let mut routes = manthan_gateway::ROUTES.to_vec();
    for route in [
        base.to_owned(),
        format!("{base}/"),
        format!("{base}/{{*path}}"),
    ] {
        // Built once per process, so leaking is bounded.
        routes.push(Box::leak(route.into_boxed_str()));
    }
    routes
}

impl Core {
    /// Opens everything a command needs, in order: database (and migrations), the `[[models]]`
    /// sync, flags, metrics, sinks, auth (one shared `SessionRegistry`).
    ///
    /// # Errors
    /// Anything that stops startup; the message names the part.
    pub async fn start(
        loaded: Loaded,
        env: BTreeMap<String, String>,
        options: CoreOptions,
    ) -> Result<Self, Error> {
        let config = &loaded.config;
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let db = open_database(config, options.migrate).await?;
        let repos = db.repos();

        let (models, aliases) = models_from_config(config, clock.now());
        repos
            .models
            .sync_config(models, aliases, clock.now())
            .await
            .map_err(|e| fail(format!("[[models]] sync: {e}")))?;
        let rows = repos.models.list(false).await?;
        let defaults: Vec<ModelFlagDefaults> = rows.iter().map(ModelFlagDefaults::from).collect();

        let (cluster, leader) = Box::pin(crate::cluster::connect(
            config,
            &db,
            &clock,
            options.watch_flags,
        ))
        .await?;

        let files = file_store(config, &env)?;
        let mut flag_options = FlagServiceOptions::new(&loaded, env, defaults);
        if !options.watch_flags {
            flag_options.poll_interval = Duration::ZERO;
        } else if config.cluster.is_cluster() {
            flag_options.poll_interval = config.cluster.flags_poll_interval;
        }
        let flags = FlagService::start(repos.flags.clone(), flag_options).await?;
        if let Some(cluster) = &cluster {
            flags.connect_feed(cluster.node_id.clone(), Arc::new(cluster.flag_feed()));
        }

        let metrics = Arc::new(Metrics::new(route_labels(config)));
        metrics.set_models(rows.iter().map(|r| r.name.clone()));
        let audit = Arc::new(DbAuditSink::new(
            repos.audit.clone(),
            clock.clone(),
            metrics.clone(),
        ));
        let usage = Arc::new(DbUsageSink::spawn(
            &repos,
            UsageWriterOptions::default(),
            metrics.clone(),
        ));

        let public_url = public_url(&loaded)?;
        let sessions = Arc::new(SessionRegistry::new());
        let tokens = JwtService::new(
            &config.auth.jwt,
            &config.data.dir,
            &public_url,
            flags.clone(),
            sessions.clone(),
        )?;
        let (attempts, cache) = crate::cluster::share_auth(cluster.as_deref(), &sessions, &clock);
        let jwt_kid = tokens.kid().to_owned();
        let signin = sign_in_deps(config, clock.clone())?;
        let auth = Arc::new(AuthService::with_sign_in(
            AuthDeps {
                repos: repos.clone(),
                flags: flags.clone(),
                audit: audit.clone(),
                clock: clock.clone(),
                hasher: Arc::new(Argon2Hasher::new(&config.auth.password)?),
                tokens: Arc::new(tokens),
                sessions,
                attempts: attempts.clone(),
                cache,
                captcha: captcha(config)?,
                mailer: mailer(config)?,
                settings: AuthSettings::from_config(config, public_url.clone()),
            },
            signin,
        ));
        // Boxed: the sync's future would make every caller's much larger.
        Box::pin(auth.sync_identity_providers(&config.auth.identity_providers))
            .await
            .map_err(|e| format!("[auth.identity_providers]: {}", e.code.as_str()))?;
        if let Some(cluster) = &cluster {
            let led = leader.clone();
            cluster.announce_with(
                crate::cluster::node_info(cluster, config, &jwt_kid, clock.now()),
                Arc::new(move || led.leads()),
            );
        }
        Ok(Self {
            loaded: Box::new(loaded),
            db,
            repos,
            flags,
            metrics,
            audit,
            usage,
            auth,
            attempts,
            files,
            cluster,
            leader,
            clock,
            public_url,
        })
    }

    /// Flushes usage rows, then waits for queued mail, each at most `budget`, then closes the
    /// database. Usage goes first: a hanging mail server must not lose it.
    pub async fn finish_within(&self, budget: Duration) {
        self.usage.shutdown(budget).await;
        if tokio::time::timeout(budget, self.auth.drain())
            .await
            .is_err()
        {
            tracing::warn!(
                budget_ms = u64::try_from(budget.as_millis()).unwrap_or(u64::MAX),
                "mail still queued at shutdown was dropped"
            );
        }
        if let Some(cluster) = &self.cluster {
            cluster.stop();
        }
        self.db.close().await;
    }

    /// [`Core::finish_within`] with [`COMMAND_BUDGET`], for the CLI commands.
    pub async fn finish(&self) {
        self.finish_within(COMMAND_BUDGET).await;
    }
}

/// The sealer from `secrets.sealing_key`, the standard providers, and the secrets of the
/// providers in `[auth.identity_providers]`.
fn sign_in_deps(config: &Config, clock: Arc<dyn Clock>) -> Result<SignInDeps, Error> {
    let sealer =
        sealer_from_config(&config.secrets).map_err(|e| format!("secrets.sealing_key: {}", e.0))?;
    let mut deps = SignInDeps::new(clock);
    deps.sealer = sealer;
    for (slug, provider) in &config.auth.identity_providers {
        if let Some(secret) = provider
            .client_secret
            .as_ref()
            .or(provider.bind_password.as_ref())
        {
            deps.config_secrets.insert(slug.clone(), secret.clone());
        }
    }
    Ok(deps)
}

/// How long a CLI command waits for its mail and usage rows before it exits.
pub const COMMAND_BUDGET: Duration = Duration::from_secs(30);

fn captcha(config: &Config) -> Result<Arc<dyn CaptchaVerifier>, Error> {
    let endpoint = Url::parse(TurnstileVerifier::SITEVERIFY_URL)?;
    let secret = config.auth.turnstile.secret.clone();
    Ok(Arc::new(TurnstileVerifier::new(
        endpoint,
        secret,
        TurnstileVerifier::TIMEOUT,
    )?))
}

/// `email.mailer`. `SmtpMailer::new` refuses `tls = "none"` for a non-loopback host, so that is a
/// startup error.
fn mailer(config: &Config) -> Result<Arc<dyn Mailer>, Error> {
    Ok(match config.email.mailer {
        MailerKind::Log => Arc::new(LogMailer::new(config.data.dir.join("mail.log"))),
        MailerKind::Smtp => Arc::new(SmtpMailer::new(&config.email)?),
    })
}

/// `files.store`: the local directory, or an S3-compatible bucket (credentials from
/// `[files.s3]` or the `AWS_*` variables in `env`).
///
/// # Errors
/// The directory cannot be made, or the bucket settings are incomplete.
pub fn file_store(
    config: &Config,
    env: &BTreeMap<String, String>,
) -> Result<Arc<dyn manthan_db::FileStore>, Error> {
    match config.files.store {
        FileStoreKind::Local => {
            let dir = config.files.local_dir(&config.data.dir);
            let store = manthan_db::LocalFileStore::open(&dir)
                .map_err(|e| fail(format!("files.dir: {e}")))?;
            Ok(Arc::new(store))
        }
        FileStoreKind::S3 => {
            let settings =
                S3Settings::from_config(&config.files.s3, &|name| env.get(name).cloned())
                    .map_err(fail)?;
            let store = S3FileStore::new(settings).map_err(|e| fail(format!("files.s3: {e}")))?;
            Ok(Arc::new(store))
        }
    }
}

/// A running server's services: [`Core`] plus sidecars, router and the [`AppState`].
pub struct Server {
    /// Database, flags, sinks, auth.
    pub core: Core,
    /// The model sidecars.
    pub sidecars: Arc<SidecarManager>,
    /// The queue router.
    pub router: Arc<QueueRouter>,
    /// What the handlers see.
    pub state: AppState,
}

impl Server {
    /// Starts the sidecar manager, then the router: after the model sync, and after the usage of
    /// the previous run was flushed at its shutdown.
    ///
    /// # Errors
    /// Bad `[backends]` config, or the database cannot be read.
    #[allow(clippy::too_many_lines)] // one linear start-up: sidecars, workers, router, state
    pub async fn start(core: Core) -> Result<Self, Error> {
        let config = Arc::new(core.loaded.config.clone());
        let workers = Arc::new(manthan_backends::WorkerDirectory::new(
            manthan_backends::backend_http_client()
                .map_err(|e| fail(format!("worker client: {e}")))?,
            config.cluster.workers.engine_key.clone(),
            core.flags.clone(),
            core.clock.clone(),
        ));
        workers.replace_all(&core.repos.workers.list().await?);
        let sidecars = Arc::new(
            SidecarManager::start_with_workers(
                config.backends.clone(),
                &config.data.dir,
                core.repos.models.clone(),
                core.flags.clone(),
                core.clock.clone(),
                workers.clone(),
            )
            .await?,
        );
        let store: Arc<dyn manthan_router::RateLimitStore> = match &core.cluster {
            Some(cluster) => Arc::new(
                ValkeyRateLimitStore::new(
                    cluster.valkey.clone(),
                    config.cluster.rate_limit_unavailable,
                )
                .with_slot_lease(config.cluster.stream_slot_lease),
            ),
            None => Arc::new(MemoryRateLimitStore::new(core.clock.clone())),
        };
        let quotas = Arc::new(manthan_router::PeriodQuotas::new(
            store.clone(),
            core.clock.clone(),
        ));
        quotas.seed(&*core.repos.usage).await?;
        let router = Arc::new(
            QueueRouter::start(RouterDeps {
                models: core.repos.models.clone(),
                usage: core.repos.usage.clone(),
                flags: core.flags.clone(),
                manager: sidecars.clone(),
                store,
                clock: core.clock.clone(),
            })
            .await?,
        );
        let global = EvalContext::default();
        let parses = core.flags.limits_max_concurrent_parses(&global).max(1);
        let registrar = manthan_gateway::admin_catalog::GatewayRegistrar::new();
        let catalog = manthan_catalog::Catalog::new(
            &config,
            core.flags.clone(),
            core.repos.clone(),
            registrar.clone(),
            core.clock.clone(),
        )
        .map_err(|e| fail(format!("model catalog: {e}")))?;
        // The key was checked when the sign-in services were built.
        let sealer = sealer_from_config(&config.secrets)
            .unwrap_or_else(|_| Arc::new(manthan_auth::sealer::NoSealer));
        let chat =
            Arc::new(manthan_gateway::chat::ChatRuntime::from_config(&config).with_sealer(sealer));
        let state = AppState {
            catalog: catalog.clone(),
            public_url: Arc::new(core.public_url.clone()),
            repos: core.repos.clone(),
            flags: core.flags.clone(),
            auth: core.auth.clone(),
            accounts: core.auth.clone(),
            signin: core.auth.clone(),
            attempts: core.attempts.clone(),
            router: router.clone(),
            quotas,
            models: sidecars.clone(),
            audit: core.audit.clone(),
            usage: core.usage.clone(),
            clock: core.clock.clone(),
            shutdown: CancellationToken::new(),
            started_at: core.clock.now(),
            site: Arc::new(Site::new(&core.public_url, &config)),
            client_ip: Arc::new(ClientIpRule::new(&config, core.loaded.proxy_secret.clone())),
            metrics: core.metrics.clone(),
            parses: Arc::new(tokio::sync::Semaphore::new(
                usize::try_from(parses).unwrap_or(1),
            )),
            ready: Arc::new(manthan_gateway::health::ReadyCache::with_checks(
                core.cluster
                    .iter()
                    .map(|c| {
                        Arc::new(crate::cluster::ValkeyReady(c.clone()))
                            as Arc<dyn manthan_gateway::health::ReadyCheck>
                    })
                    .collect(),
            )),
            files: core.files.clone(),
            cluster: Some(Arc::new(crate::cluster::Peers::start(
                &config,
                core.cluster.clone(),
                core.leader.clone(),
                &chat,
                core.clock.clone(),
            ))),
            chat,
            workers,
            moderation: Arc::new(manthan_gateway::moderation::Moderator::from_config(
                &config.abuse.moderation,
            )),
            config,
        };
        manthan_gateway::body::watch_parse_limit(&state);
        manthan_gateway::workers::spawn_sync(&state);
        manthan_gateway::health::ReadyCache::spawn_refresh(
            &state,
            manthan_gateway::health::READY_REFRESH,
        );
        manthan_gateway::responses_api::spawn_purge(&state);
        registrar.bind(state.clone());
        // Jobs a restart interrupted (api.md § Model catalog).
        match catalog.recover().await {
            Ok(0) => {}
            Ok(n) => tracing::info!(resumed = n, "catalog downloads resumed"),
            Err(error) => tracing::warn!(%error, "catalog recovery failed"),
        }
        Ok(Self {
            core,
            sidecars,
            router,
            state,
        })
    }
}
