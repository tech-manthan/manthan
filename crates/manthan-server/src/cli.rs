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
    /// Apply pending database migrations.
    Migrate(DbArgs),
    /// Accounts, from the command line (full rights, audited as `cli`).
    #[command(subcommand)]
    Admin(AdminCommand),
    /// Read and change feature flags (overrides are audited as `cli`).
    #[command(subcommand)]
    Flags(FlagsCommand),
    /// Check the configuration, database, files and models.
    Doctor(DbArgs),
    /// Print the merged configuration with the source of each value.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Print the version.
    Version,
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

/// `--database-url`.
#[derive(Debug, Args, Default)]
pub struct DbArgs {
    /// `database.url`. Prefer `MANTHAN_DATABASE__URL` for a URL with a password: arguments are
    /// visible to other processes.
    #[arg(long, value_name = "URL")]
    pub database_url: Option<String>,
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
