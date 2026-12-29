//! MCP servers and the OS sandbox for a CLI session, and `manthan mcp add|remove|list|get|login`.
//!
//! The session part reads every `mcp.json` scope (managed, local, project, user, plugins) under
//! the settings' allow and deny lists and hands the result to the agent, with stdio servers
//! started in the session's sandbox when it is on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use manthan_agent_core::AgentConfig;
use manthan_agent_core::mcp::{McpSetup, SandboxProcessWrapper};
use manthan_extensibility::plugins::PluginMcp;
use manthan_mcp::oauth::CredentialStore;
use manthan_mcp::{
    McpScope, McpServerConfig, McpSources, PluginServers, RmcpConnector, ServerPolicy, scope_name,
};
use manthan_sandbox::policy::PolicyInputs;
use manthan_sandbox::session::{SessionSandbox, SessionSettings};
use manthan_settings::EffectiveSettings;
use manthan_store::ManthanHome;

use crate::error::CliError;
use crate::project::Project;

/// `manthan mcp …`.
#[derive(Debug, clap::Subcommand)]
pub enum McpAction {
    /// Add a server: `manthan mcp add NAME -- COMMAND ARGS…`, or `--url URL` for HTTP.
    Add {
        /// Server name (letters, digits, '-' and '_').
        name: String,
        /// Where to write it: user, project or local.
        #[arg(long, short = 's', default_value = "local")]
        scope: String,
        /// The server's URL (streamable HTTP, or legacy SSE with `--sse`).
        #[arg(long, conflicts_with = "command")]
        url: Option<String>,
        /// The URL is a legacy SSE endpoint.
        #[arg(long, requires = "url")]
        sse: bool,
        /// `KEY=VALUE` environment for a stdio server (repeatable).
        #[arg(long, short = 'e')]
        env: Vec<String>,
        /// `Name: value` header for an HTTP server (repeatable).
        #[arg(long, short = 'H')]
        header: Vec<String>,
        /// Replace a server of the same name.
        #[arg(long)]
        replace: bool,
        /// The command and its arguments, after `--`.
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Remove a server from a scope.
    Remove {
        /// Server name.
        name: String,
        /// user, project or local.
        #[arg(long, short = 's', default_value = "local")]
        scope: String,
    },
    /// List the servers this project would start, and the ones it skips.
    List,
    /// Show one server's settings.
    Get {
        /// Server name.
        name: String,
    },
    /// Sign in to an HTTP server that asks for OAuth; prints the address to open.
    Login {
        /// Server name.
        name: String,
        /// Seconds to wait for the browser to come back.
        #[arg(long, default_value_t = 300)]
        timeout: u64,
    },
}

/// Prepares the OS sandbox from `[sandbox]` in config and the merged `sandbox` settings.
/// `None` when it is off or unavailable (the reason is added to `warnings`).
pub async fn prepare_sandbox(
    config: &AgentConfig,
    settings: &EffectiveSettings,
    home: &ManthanHome,
    project: &Project,
    warnings: &mut Vec<String>,
) -> Option<(SessionSandbox, SessionSettings)> {
    let merged = settings.effective_sandbox();
    let session = SessionSettings {
        enabled: merged.enabled.as_ref().map(|s| s.value),
        allow_unsandboxed_commands: merged.allow_unsandboxed_commands.as_ref().map(|s| s.value),
        denied_domains: merged
            .denied_domains
            .iter()
            .map(|s| s.value.clone())
            .collect(),
    };
    if !config.sandbox.enabled && session.enabled != Some(true) {
        return None;
    }
    let inputs = PolicyInputs {
        project_root: project.root.clone(),
        read_only: false,
        writable_roots: merged
            .writable_roots
            .iter()
            .map(|s| s.value.clone())
            .collect(),
        allowed_domains: merged
            .allowed_domains
            .iter()
            .map(|s| s.value.clone())
            .collect(),
        user_home: std::env::home_dir(),
        manthan_home: Some(home.root().to_path_buf()),
    };
    match SessionSandbox::prepare(&config.sandbox, &session, &inputs).await {
        Ok(s) if s.sandbox.is_some() => Some((s, session)),
        Ok(_) => None,
        Err(e) => {
            warnings.push(format!("the OS sandbox did not start: {e}"));
            None
        }
    }
}

fn sources(home: &ManthanHome, project: Option<&Project>, plugins: &[PluginMcp]) -> McpSources {
    let managed =
        manthan_settings::managed_settings_path().and_then(|p| p.parent().map(Path::to_path_buf));
    let mut s = McpSources::standard(
        home.root(),
        project.map(|p| p.root.as_path()),
        managed.as_deref(),
    );
    s.plugins = plugins
        .iter()
        .map(|p| PluginServers {
            plugin: p.plugin.clone(),
            json: p.to_mcp_json(),
        })
        .collect();
    s
}

fn policy(settings: &EffectiveSettings, trusted: bool) -> ServerPolicy {
    let names =
        |v: &[manthan_settings::Sourced<String>]| v.iter().map(|s| s.value.clone()).collect();
    ServerPolicy {
        trusted,
        enable_all_project: settings
            .enable_all_project_mcp_servers
            .as_ref()
            .is_some_and(|s| s.value),
        enabled_project: names(&settings.enabled_mcpjson_servers),
        disabled_project: names(&settings.disabled_mcpjson_servers),
        allowed: settings
            .allowed_mcp_servers
            .as_ref()
            .map(|s| s.value.clone()),
        denied: names(&settings.denied_mcp_servers),
    }
}

/// The servers for a session (`None` when `[mcp]` is off).
#[must_use]
#[allow(clippy::too_many_arguments)] // the parts of the runtime it reads
pub fn session_setup(
    config: &AgentConfig,
    settings: &EffectiveSettings,
    home: &ManthanHome,
    project: &Project,
    trusted: bool,
    plugins: &[PluginMcp],
    sandbox: Option<&SessionSandbox>,
    warnings: &mut Vec<String>,
) -> Option<McpSetup> {
    if !config.mcp.enabled {
        return None;
    }
    let loaded = manthan_mcp::load::load(
        &sources(home, Some(project), plugins),
        &policy(settings, trusted),
    );
    warnings.extend(loaded.warnings);
    let mut connector = RmcpConnector::new(config.mcp.clone(), project.cwd.clone())
        .with_credentials(CredentialStore::in_home(home.root()));
    if let Some(sb) = sandbox.and_then(|s| s.sandbox.clone()) {
        connector = connector.with_wrapper(Arc::new(SandboxProcessWrapper(sb)));
    }
    Some(McpSetup {
        connector: Arc::new(connector),
        servers: loaded.servers,
        skipped: loaded.skipped,
        roots: vec![project.root.clone()],
    })
}

fn scope_of(text: &str) -> Result<McpScope, CliError> {
    match text {
        "user" => Ok(McpScope::User),
        "project" => Ok(McpScope::Project),
        "local" => Ok(McpScope::Local),
        other => Err(CliError::Config(format!(
            "scope {other:?}: use user, project or local"
        ))),
    }
}

fn pairs(list: &[String], sep: char, what: &str) -> Result<BTreeMap<String, String>, CliError> {
    list.iter()
        .map(|item| {
            item.split_once(sep)
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                .filter(|(k, _)| !k.is_empty())
                .ok_or_else(|| CliError::Config(format!("{what} {item:?}: expected KEY{sep}VALUE")))
        })
        .collect()
}

fn describe(config: &McpServerConfig) -> String {
    match config {
        McpServerConfig::Stdio { command, args, .. } => {
            let mut s = format!("stdio: {command}");
            for a in args {
                s.push(' ');
                s.push_str(a);
            }
            s
        }
        McpServerConfig::Http { url, .. } => format!("http: {url}"),
        McpServerConfig::Sse { url, .. } => format!("sse: {url}"),
    }
}

/// Runs one `manthan mcp` action and returns the lines to print.
///
/// # Errors
/// A bad scope or argument, a file that cannot be read or written, a failed sign-in.
#[allow(clippy::too_many_lines)] // one arm per action
pub async fn run(
    home: &ManthanHome,
    project: Option<&Project>,
    settings: &EffectiveSettings,
    trusted: bool,
    plugins: &[PluginMcp],
    action: McpAction,
) -> Result<Vec<String>, CliError> {
    let all = sources(home, project, plugins);
    let file_for = |scope: McpScope| -> Result<PathBuf, CliError> {
        all.file(scope).map(Path::to_path_buf).ok_or_else(|| {
            CliError::Config(format!(
                "the {} scope needs a project (run this inside one)",
                scope_name(scope)
            ))
        })
    };
    let mcp_err = |e: manthan_mcp::McpError| CliError::Config(e.to_string());
    match action {
        McpAction::Add {
            name,
            scope,
            url,
            sse,
            env,
            header,
            replace,
            command,
        } => {
            let scope = scope_of(&scope)?;
            let config = match (url, command.split_first()) {
                (Some(url), _) if sse => McpServerConfig::Sse {
                    url,
                    headers: pairs(&header, ':', "header")?,
                },
                (Some(url), _) => McpServerConfig::Http {
                    url,
                    headers: pairs(&header, ':', "header")?,
                    oauth: None,
                },
                (None, Some((program, args))) => McpServerConfig::Stdio {
                    command: program.clone(),
                    args: args.to_vec(),
                    env: pairs(&env, '=', "env")?,
                    cwd: None,
                },
                (None, None) => {
                    return Err(CliError::Config(
                        "give --url URL, or the command after --".into(),
                    ));
                }
            };
            let path = file_for(scope)?;
            let line = format!(
                "Added {name} ({}) to the {} scope.",
                describe(&config),
                scope_name(scope)
            );
            manthan_mcp::load::add_server(&path, &name, config, replace).map_err(mcp_err)?;
            Ok(vec![line])
        }
        McpAction::Remove { name, scope } => {
            let scope = scope_of(&scope)?;
            if manthan_mcp::load::remove_server(&file_for(scope)?, &name).map_err(mcp_err)? {
                Ok(vec![format!(
                    "Removed {name} from the {} scope.",
                    scope_name(scope)
                )])
            } else {
                Err(CliError::Config(format!(
                    "no server named {name} in the {} scope",
                    scope_name(scope)
                )))
            }
        }
        McpAction::List => {
            let loaded = manthan_mcp::load::load(&all, &policy(settings, trusted));
            let mut out = loaded.warnings;
            if loaded.servers.is_empty() && loaded.skipped.is_empty() {
                out.push("No MCP servers. Add one with `manthan mcp add`.".into());
            }
            for s in &loaded.servers {
                out.push(format!(
                    "{}  [{}]  {}",
                    s.name,
                    scope_name(s.scope),
                    describe(&s.config)
                ));
            }
            for s in &loaded.skipped {
                out.push(format!(
                    "{}  [{}]  skipped: {}",
                    s.server.name,
                    scope_name(s.server.scope),
                    s.reason
                ));
            }
            Ok(out)
        }
        McpAction::Get { name } => {
            let loaded = manthan_mcp::load::load(&all, &policy(settings, trusted));
            let found = loaded
                .servers
                .iter()
                .map(|s| (s, None))
                .chain(
                    loaded
                        .skipped
                        .iter()
                        .map(|s| (&s.server, Some(s.reason.to_string()))),
                )
                .find(|(s, _)| s.name == name);
            let Some((server, skipped)) = found else {
                return Err(CliError::Config(format!("no MCP server named {name}")));
            };
            let mut out = vec![
                name.clone(),
                format!("  scope: {}", scope_name(server.scope)),
                format!("  {}", describe(&server.config)),
            ];
            if let McpServerConfig::Stdio { env, .. } = &server.config {
                out.extend(env.keys().map(|k| format!("  env: {k}=…")));
            }
            if let McpServerConfig::Http { headers, .. } | McpServerConfig::Sse { headers, .. } =
                &server.config
            {
                out.extend(headers.keys().map(|k| format!("  header: {k}: …")));
            }
            if let Some(reason) = skipped {
                out.push(format!("  skipped: {reason}"));
            }
            Ok(out)
        }
        McpAction::Login { name, timeout } => {
            let loaded = manthan_mcp::load::load(&all, &policy(settings, trusted));
            let Some(server) = loaded.servers.iter().find(|s| s.name == name) else {
                return Err(CliError::Config(format!(
                    "no MCP server named {name} that may start"
                )));
            };
            let resolved = server
                .resolve(&manthan_mcp::expand::env_lookup)
                .map_err(mcp_err)?;
            let McpServerConfig::Http { url, oauth, .. } = resolved else {
                return Err(CliError::Config(format!(
                    "{name} is not an HTTP server; only those sign in"
                )));
            };
            let http = reqwest::Client::new();
            let Some(challenge) = manthan_mcp::oauth::probe(&http, &url)
                .await
                .map_err(mcp_err)?
            else {
                return Ok(vec![format!("{name} does not ask for sign-in.")]);
            };
            let pending =
                manthan_mcp::oauth::begin_sign_in(&http, &url, &challenge, oauth.as_ref())
                    .await
                    .map_err(mcp_err)?;
            eprintln!(
                "Open this address to sign in to {name}:\n\n  {}\n",
                pending.authorize_url()
            );
            pending
                .finish(
                    &CredentialStore::in_home(home.root()),
                    Duration::from_secs(timeout),
                )
                .await
                .map_err(mcp_err)?;
            Ok(vec![format!(
                "Signed in to {name}. The next turn connects with the new token."
            )])
        }
    }
}
