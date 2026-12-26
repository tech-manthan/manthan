//! Command-line arguments (`docs/specs/config.md` § CLI flags).

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Manthan Server: an OpenAI-compatible gateway for local models.
#[derive(Debug, Parser)]
#[command(name = "manthan-server", version, about)]
pub struct Cli {
    /// The config file (else `MANTHAN_CONFIG`, else `./manthan.toml`).
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

/// The subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the server.
    Serve(ServeArgs),
    /// Run as a Windows service (started by the Service Control Manager, not by hand).
    #[command(subcommand)]
    Service(ServiceCommand),
    /// Apply pending database migrations.
    Migrate(DbArgs),
    /// Database tools: copy a SQLite database into PostgreSQL.
    #[command(subcommand)]
    Db(DbCommand),
    /// Accounts, from the command line (full rights, audited as `cli`).
    #[command(subcommand)]
    Admin(AdminCommand),
    /// Read and change feature flags (overrides are audited as `cli`).
    #[command(subcommand)]
    Flags(FlagsCommand),
    /// Model catalog: Hugging Face GGUF search and install, Ollama import.
    #[command(subcommand)]
    Models(ModelsCommand),
    /// Check the setup read-only: config, database, files, models, memory, disk, listener, the
    /// public URL with TLS, an SSE stream through it, and the exposure provider.
    Doctor(DoctorArgs),
    /// Print the merged configuration with the source of each value.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Print the version.
    Version,
    /// Documentation site helpers (for building the docs; not for operators).
    #[command(subcommand, hide = true)]
    Docs(DocsCommand),
}

/// `docs …` (hidden).
#[derive(Debug, Subcommand)]
pub enum DocsCommand {
    /// Write the generated reference pages (flags, settings, HTTP API) under `DIR`, the content
    /// root of the docs site (`docs/site/src/content/docs`).
    Gen {
        /// The content root.
        #[arg(value_name = "DIR")]
        dir: PathBuf,
        /// Write nothing; fail if a page is missing or differs.
        #[arg(long)]
        check: bool,
    },
}

/// `serve` flags; each maps to the config key of the same name.
#[derive(Debug, Args, Default)]
pub struct ServeArgs {
    /// `server.bind`.
    #[arg(long, value_name = "ADDR")]
    pub bind: Option<String>,
    /// `exposure.public_url`.
    #[arg(long, value_name = "URL")]
    pub public_url: Option<String>,
    /// `database.url`.
    #[command(flatten)]
    pub db: DbArgs,
    /// `telemetry.log_format`.
    #[arg(long, value_enum)]
    pub log_format: Option<LogFormatArg>,
}

/// `service` subcommands.
#[derive(Debug, Subcommand)]
pub enum ServiceCommand {
    /// Serve under the Windows Service Control Manager: report running, and on stop or shutdown
    /// drain streams and stop sidecars like Ctrl-C does for `serve`. Windows only.
    Run(ServiceRunArgs),
}

/// `service run` flags.
#[derive(Debug, Args)]
pub struct ServiceRunArgs {
    /// The service name it is registered under (`deploy/windows/install.ps1 -ServiceName`).
    #[arg(long, value_name = "NAME", default_value = "ManthanServer")]
    pub name: String,
    /// Append the log here (a service has no console). Default: `{data.dir}/manthan-server.log`.
    #[arg(long, value_name = "PATH")]
    pub log_file: Option<PathBuf>,
    /// Change to this directory first: services start in `System32`, and relative paths in the
    /// config (`data`, `models`) resolve against the working directory.
    #[arg(long, value_name = "DIR")]
    pub work_dir: Option<PathBuf>,
    /// The same flags as `serve`.
    #[command(flatten)]
    pub serve: ServeArgs,
}

/// `doctor` flags. Nothing here writes, starts or stops anything.
#[derive(Debug, Args, Default)]
pub struct DoctorArgs {
    /// `database.url`.
    #[command(flatten)]
    pub db: DbArgs,
    /// One JSON object instead of text lines.
    #[arg(long)]
    pub json: bool,
    /// Skip the checks that use the network (public URL, SSE).
    #[arg(long)]
    pub offline: bool,
    /// Skip a check by name; repeatable.
    #[arg(long, value_name = "CHECK", value_parser = clap::builder::PossibleValuesParser::new(crate::doctor::CHECKS))]
    pub skip: Vec<String>,
    /// Read the API key for the SSE check from this file (first line). Never pass a key as an
    /// argument.
    #[arg(long, value_name = "PATH")]
    pub api_key_file: Option<PathBuf>,
    /// Read the API key for the SSE check from this environment variable.
    #[arg(long, value_name = "NAME", default_value = crate::doctor::API_KEY_ENV)]
    pub api_key_env: String,
    /// Model for the SSE check (default: the first enabled chat model).
    #[arg(long, value_name = "NAME")]
    pub model: Option<String>,
    /// Seconds to wait for each network probe and helper program.
    #[arg(long, value_name = "SECS", default_value_t = 10)]
    pub timeout: u64,
    /// Seconds to wait for the whole SSE stream (a model may have to load first).
    #[arg(long, value_name = "SECS", default_value_t = 120)]
    pub sse_timeout: u64,
}

/// `--database-url`.
#[derive(Debug, Args, Default)]
pub struct DbArgs {
    /// `database.url`. Prefer `MANTHAN_DATABASE__URL` for a URL with a password: arguments are
    /// visible to other processes.
    #[arg(long, value_name = "URL")]
    pub database_url: Option<String>,
}

/// `db …`.
#[derive(Debug, Subcommand)]
pub enum DbCommand {
    /// Copy every row of a SQLite database into a new, empty PostgreSQL database, then check
    /// that both hold the same rows. Stop the server first: the copy refuses while another
    /// program writes the SQLite file. Neither database's URL is printed.
    Copy(DbCopyArgs),
}

/// `db copy` flags.
#[derive(Debug, Args)]
pub struct DbCopyArgs {
    /// The SQLite database: a `sqlite:` URL or a file path. Default: `database.url` (or
    /// `database.url_file`) of the config.
    #[arg(long, value_name = "URL|PATH", conflicts_with = "from_file")]
    pub from: Option<String>,
    /// Read `--from` from the first line of this file.
    #[arg(long, value_name = "PATH")]
    pub from_file: Option<PathBuf>,
    /// The PostgreSQL database, `postgres://user:password@host:port/name`. Prefer `--to-file`:
    /// arguments are visible to other processes.
    #[arg(
        long,
        value_name = "URL",
        conflicts_with = "to_file",
        required_unless_present = "to_file"
    )]
    pub to: Option<String>,
    /// Read `--to` from the first line of this file (keep it mode 0600).
    #[arg(long, value_name = "PATH")]
    pub to_file: Option<PathBuf>,
    /// Check both databases and count the rows to copy; write nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Rows sent to PostgreSQL in one statement.
    #[arg(long, value_name = "N", default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=100_000))]
    pub batch_rows: u32,
}

/// `telemetry.log_format`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum LogFormatArg {
    /// Pretty on a terminal, JSON otherwise.
    Auto,
    /// Human-readable.
    Pretty,
    /// One JSON object per line.
    Json,
}

impl LogFormatArg {
    /// The config value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Pretty => "pretty",
            Self::Json => "json",
        }
    }
}

/// `admin …`.
#[derive(Debug, Subcommand)]
pub enum AdminCommand {
    /// Create a user. Without `--password-stdin` a reset link is mailed (see `email.mailer`).
    CreateUser {
        /// Email address.
        #[arg(long)]
        email: String,
        /// Display name.
        #[arg(long)]
        name: Option<String>,
        /// Make the user an admin (the way back in after a lockout).
        #[arg(long)]
        admin: bool,
        /// Plan name (default: the flag `plans.invited`).
        #[arg(long)]
        plan: Option<String>,
        /// Read the initial password from the first line of standard input.
        #[arg(long)]
        password_stdin: bool,
    },
    /// Create an invite and print its code and link once.
    Invite {
        /// `member` or `admin` (admin invites need `--email` and one use).
        #[arg(long, default_value = "member")]
        role: String,
        /// Plan name.
        #[arg(long)]
        plan: Option<String>,
        /// How many sign-ups it allows.
        #[arg(long)]
        max_uses: Option<u32>,
        /// Lifetime, e.g. `7d`.
        #[arg(long)]
        expires_in: Option<String>,
        /// Only this address may use it.
        #[arg(long)]
        email: Option<String>,
        /// A note for admins.
        #[arg(long)]
        note: Option<String>,
    },
    /// Mail a password reset link to a user.
    ResetPassword {
        /// The user's email address.
        #[arg(long)]
        email: String,
    },
    /// Disable an account: its sessions end and its API keys stop working (audited, as `cli`).
    DisableUser {
        /// The user's email address.
        #[arg(long)]
        email: String,
    },
    /// Enable a disabled account again.
    EnableUser {
        /// The user's email address.
        #[arg(long)]
        email: String,
    },
    /// End every session of a user (signed out everywhere).
    SignOut {
        /// The user's email address.
        #[arg(long)]
        email: String,
    },
    /// Revoke every API key of a user.
    RevokeKeys {
        /// The user's email address.
        #[arg(long)]
        email: String,
    },
}

/// `flags …`.
#[derive(Debug, Subcommand)]
pub enum FlagsCommand {
    /// Every flag with its value and source.
    List {
        /// Only keys starting with this.
        #[arg(long, default_value = "")]
        prefix: String,
    },
    /// One flag with its definition, override and rules.
    Get {
        /// Flag key.
        key: String,
    },
    /// Set an override (JSON value; anything that is not JSON is taken as a string).
    Set {
        /// Flag key.
        key: String,
        /// The value, e.g. `true`, `5`, `open`, `'["a","b"]'`.
        value: String,
        /// Why.
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Remove the override.
    Clear {
        /// Flag key.
        key: String,
    },
    /// How a flag resolves, layer by layer.
    Explain {
        /// Flag key.
        key: String,
        /// For this user (`usr_…` or email).
        #[arg(long)]
        user: Option<String>,
    },
}

/// `config …`.
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// The merged configuration; secrets shown as `<redacted>`.
    Show,
}

/// `models …` (api.md § Model catalog). Same checks and flags as the admin API; jobs run in this
/// process, are audited as `cli`, and a running server sees new models after a restart.
#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// The curated list.
    Curated,
    /// Search Hugging Face for GGUF repos.
    Search {
        /// Search text.
        query: String,
        /// At most this many (1–50).
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Installable variants of a repo.
    Files {
        /// `owner/name`.
        repo: String,
        /// Branch, tag or commit.
        #[arg(long)]
        revision: Option<String>,
        /// Context for the memory estimate.
        #[arg(long)]
        ctx_size: Option<u32>,
    },
    /// Download, verify and register one variant; waits for it.
    Install(InstallArgs),
    /// Catalog jobs, newest first.
    Downloads {
        /// Only this status.
        #[arg(long)]
        status: Option<String>,
    },
    /// Models in the local Ollama store.
    OllamaList,
    /// Import a model from the local Ollama store; waits for it.
    ImportOllama(ImportArgs),
}

/// Registration fields of `install` and `import-ollama`.
#[derive(Debug, Args)]
pub struct ModelArgs {
    /// Model name in Manthan.
    #[arg(long)]
    pub name: String,
    /// Display name.
    #[arg(long)]
    pub display_name: Option<String>,
    /// Capabilities, comma separated (default chat,completions).
    #[arg(long, value_delimiter = ',')]
    pub capabilities: Option<Vec<String>>,
    /// `--ctx-size` of the sidecar (default 8192).
    #[arg(long)]
    pub ctx_size: Option<u32>,
    /// Slots.
    #[arg(long)]
    pub parallel: Option<u32>,
    /// Cap on `max_tokens`.
    #[arg(long)]
    pub max_output_tokens: Option<u32>,
    /// Accept the model's licence (required).
    #[arg(long)]
    pub accept_license: bool,
}

/// `models install`.
#[derive(Debug, Args)]
pub struct InstallArgs {
    /// `owner/name`.
    pub repo: String,
    /// The files of one variant (all shards of a split model).
    #[arg(required = true)]
    pub files: Vec<String>,
    /// Branch, tag or commit (default main).
    #[arg(long)]
    pub revision: Option<String>,
    /// A vision projector of the repo.
    #[arg(long)]
    pub mmproj: Option<String>,
    /// Registration fields.
    #[command(flatten)]
    pub model: ModelArgs,
}

/// `models import-ollama`.
#[derive(Debug, Args)]
pub struct ImportArgs {
    /// `name`, `name:tag` or `namespace/name:tag`.
    pub ollama_name: String,
    /// Registration fields.
    #[command(flatten)]
    pub model: ModelArgs,
}
