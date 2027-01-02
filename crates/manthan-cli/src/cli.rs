//! Command-line arguments (`docs/specs/agent-interfaces.md` § CLI).

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use manthan_agent_protocol::PermissionMode;

use crate::exec::OutputFormat;

/// `manthan`: a coding agent for your terminal.
#[derive(Debug, Parser)]
#[command(
    name = "manthan",
    version,
    about = "A coding agent for your terminal: it reads and edits your project and runs \
commands, asking before it changes anything.",
    long_about = None,
    after_help = "Run `manthan` in a project to start the interactive interface; \
`manthan exec \"<task>\"` runs one task for scripts.\n\
Exit codes: 0 done, 1 the task or command failed, 2 a usage or configuration problem \
(also a rejected login or API key), 130 interrupted."
)]
pub struct Cli {
    /// Settings shared by every command.
    #[command(flatten)]
    pub global: Global,
    /// Open the TUI on this project's most recent session.
    #[arg(long = "continue", short = 'c', conflicts_with = "resume")]
    pub continue_session: bool,
    /// Open the TUI on an earlier session: this id, or (without one) choose from a list.
    #[arg(
        long,
        short = 'r',
        value_name = "THREAD_ID",
        num_args = 0..=1,
        default_missing_value = ""
    )]
    pub resume: Option<String>,
    /// Run this command (none: the interactive TUI).
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Options of every command.
#[derive(Debug, Clone, Args)]
pub struct Global {
    /// Use this config file instead of `<home>/config.toml` (also `MANTHAN_CLI_CONFIG`).
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// Model as `<provider>/<model>` (also `MANTHAN_CLI_MODEL`).
    #[arg(long, short = 'm', global = true, value_name = "PROVIDER/MODEL")]
    pub model: Option<String>,
    /// Permission mode to start in.
    #[arg(long, global = true, value_parser = parse_mode)]
    pub mode: Option<PermissionMode>,
    /// Allow rule, e.g. `Bash(npm test:*)` (repeatable).
    #[arg(long = "allow", global = true, value_name = "RULE")]
    pub allow: Vec<String>,
    /// Ask rule (repeatable).
    #[arg(long = "ask", global = true, value_name = "RULE")]
    pub ask: Vec<String>,
    /// Deny rule (repeatable).
    #[arg(long = "deny", global = true, value_name = "RULE")]
    pub deny: Vec<String>,
    /// Extra settings for this run: a settings file, or a JSON object such as
    /// `'{"permissions": {"deny": ["WebFetch"]}}'`. Above the project and user files, below
    /// managed settings and server policy.
    #[arg(long, global = true, value_name = "FILE_OR_JSON")]
    pub settings: Option<String>,
    /// Set a `config.toml` key for this run, e.g. `--set ui.suggestions=false` (repeatable;
    /// wins over the file and the environment).
    #[arg(long = "set", global = true, value_name = "KEY=VALUE")]
    pub set: Vec<String>,
    /// Honour this project's own `.manthan/settings*.json` without asking
    /// (provisional).
    #[arg(long, global = true)]
    pub trust_project: bool,
    /// Draw the first frame of the TUI, print the time it took, and exit (startup
    /// measurement).
    #[arg(long, hide = true)]
    pub exit_after_first_frame: bool,
}

fn parse_mode(text: &str) -> Result<PermissionMode, String> {
    serde_json::from_value(serde_json::Value::String(text.to_owned()))
        .map_err(|_| format!("{text}: use default, accept-edits, plan, auto or bypass"))
}

/// Subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run one task without the TUI (for scripts and CI). Approvals come from rules and flags
    /// only: anything that would ask is denied with a note.
    Exec {
        /// The task (`-` reads it from stdin).
        task: String,
        /// Output format.
        #[arg(long, short = 'o', value_enum, default_value_t = OutputFormat::Text)]
        output: OutputFormat,
        /// Continue this session instead of starting one.
        #[arg(long, value_name = "THREAD_ID")]
        resume: Option<String>,
    },
    /// Log in to Manthan Server with the device flow.
    Login {
        /// The server's URL (its `public_url`); default: `[server] url` from config.
        url: Option<String>,
        /// `client_id` the server accepts for the device flow.
        #[arg(long, default_value = crate::server::DEFAULT_CLIENT_ID)]
        client_id: String,
        /// Provider name to write into `config.toml`.
        #[arg(long, default_value = "manthan")]
        provider: String,
    },
    /// Log out of Manthan Server and delete the stored tokens.
    Logout {
        /// The server (default: `[server] url`).
        url: Option<String>,
    },
    /// Show the configuration, login and project state (no network).
    Status,
    /// Open the TUI on an earlier session (default: this project's most recent).
    Resume {
        /// Thread id (`thr_…`).
        thread: Option<String>,
    },
    /// List or search sessions.
    Sessions {
        /// What to do.
        #[command(subcommand)]
        action: SessionsAction,
    },
    /// Edit `config.toml`.
    Config {
        /// What to do.
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Serve the agent over JSON-RPC for editors and SDKs (needs `[app_server] enabled =
    /// true`).
    AppServer {
        /// `stdio`, `ws://127.0.0.1:<port>` (loopback; port 0 picks one) or `unix:<path>`.
        #[arg(long, default_value = "stdio")]
        listen: String,
    },
    /// Serve the agent over the Agent Client Protocol on stdio, for Zed, JetBrains IDEs and
    /// Neovim or Emacs plugins (the editor starts it).
    Acp,
    /// Plugins and marketplaces: install, switch on and off, update, sign.
    Plugin {
        /// What to do.
        #[command(subcommand)]
        action: crate::plugins::PluginAction,
    },
    /// MCP servers: add, remove, list, show, sign in.
    Mcp {
        /// What to do.
        #[command(subcommand)]
        action: crate::tui::mcp::McpAction,
    },
}

/// `manthan sessions ...`.
#[derive(Debug, Subcommand)]
pub enum SessionsAction {
    /// Sessions, newest first.
    List {
        /// Every project, not only this one.
        #[arg(long)]
        all: bool,
        /// Most sessions to show.
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Full-text search over messages.
    Search {
        /// Words to find.
        query: String,
        /// Every project, not only this one.
        #[arg(long)]
        all: bool,
    },
}

/// `manthan config ...`.
#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Add a provider (no URL or model is built in: give them, or answer the prompts).
    Init {
        /// Provider name, e.g. `anthropic`.
        #[arg(long)]
        provider: String,
        /// Wire protocol: `anthropic`, `openai`, `openai-compatible`, `manthan-server`.
        #[arg(long)]
        kind: Option<String>,
        /// API base URL.
        #[arg(long)]
        base_url: Option<String>,
        /// Environment variable holding the API key.
        #[arg(long)]
        api_key_env: Option<String>,
        /// Model id to select.
        #[arg(long = "default-model")]
        default_model: Option<String>,
    },
    /// Print the config file's path.
    Path,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn arguments_parse() {
        Cli::command().debug_assert();
        let cli = Cli::parse_from([
            "manthan",
            "exec",
            "fix the test",
            "--output",
            "stream-json",
            "--allow",
            "Bash(cargo test:*)",
            "--mode",
            "accept-edits",
        ]);
        assert_eq!(cli.global.allow, vec!["Bash(cargo test:*)".to_owned()]);
        assert_eq!(cli.global.mode, Some(PermissionMode::AcceptEdits));
        let Some(Command::Exec { task, output, .. }) = cli.command else {
            panic!()
        };
        assert_eq!(task, "fix the test");
        assert_eq!(output, OutputFormat::StreamJson);
        assert!(Cli::try_parse_from(["manthan", "--mode", "yolo"]).is_err());
        let cli = Cli::parse_from([
            "manthan",
            "--mode",
            "auto",
            "--settings",
            r#"{"permissions": {"deny": ["WebFetch"]}}"#,
        ]);
        assert_eq!(cli.global.mode, Some(PermissionMode::Auto));
        assert!(cli.global.settings.unwrap().starts_with('{'));
        let cli = Cli::parse_from(["manthan"]);
        assert!(cli.command.is_none());
    }
}
