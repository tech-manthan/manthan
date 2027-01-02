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
use manthan_agent_protocol::{McpServerState, McpServerStatus};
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
    /// Offer this agent's built-in tools and `run_agent` to an MCP client over stdio. Calls
    /// follow this project's permission rules; anything that would ask is denied.
    Serve,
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

/// Adds the MCP servers an editor sent (ACP `session/new`) to a session's servers: each must
/// pass the allow and deny lists; one with the name of a configured server replaces it. A
/// server the lists refuse is shown as disabled with the reason.
pub fn add_client_servers(
    setup: &mut McpSetup,
    servers: Vec<manthan_mcp::ScopedServer>,
    settings: &EffectiveSettings,
    trusted: bool,
) {
    merge_client_servers(
        &mut setup.servers,
        &mut setup.skipped,
        servers,
        &policy(settings, trusted),
    );
}

fn merge_client_servers(
    servers: &mut Vec<manthan_mcp::ScopedServer>,
    skipped: &mut Vec<manthan_mcp::SkippedServer>,
    client: Vec<manthan_mcp::ScopedServer>,
    policy: &ServerPolicy,
) {
    for server in client {
        let refused = policy.denied.contains(&server.name)
            || policy
                .allowed
                .as_ref()
                .is_some_and(|a| !a.is_empty() && !a.contains(&server.name));
        servers.retain(|s| s.name != server.name);
        skipped.retain(|s| s.server.name != server.name);
        if refused {
            skipped.push(manthan_mcp::SkippedServer {
                server,
                reason: manthan_mcp::load::SkipReason::NotAllowed,
            });
        } else {
            servers.push(server);
        }
    }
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
            let line = sign_in(
                home,
                &loaded.servers,
                &name,
                Duration::from_secs(timeout),
                |url| eprintln!("Open this address to sign in to {name}:\n\n  {url}\n"),
            )
            .await?;
            Ok(vec![line])
        }
        McpAction::Serve => Err(CliError::Config(
            "`manthan mcp serve` runs from the command line".into(),
        )),
    }
}

/// Signs in to the HTTP server `name` of `servers`: `show` gets the address to open; the
/// answer is the line to show when it is done.
///
/// # Errors
/// No such server, not an HTTP server, or the sign-in failed or timed out.
pub async fn sign_in(
    home: &ManthanHome,
    servers: &[manthan_mcp::ScopedServer],
    name: &str,
    timeout: Duration,
    show: impl FnOnce(&str),
) -> Result<String, CliError> {
    let mcp_err = |e: manthan_mcp::McpError| CliError::Config(e.to_string());
    let Some(server) = servers.iter().find(|s| s.name == name) else {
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
        return Ok(format!("{name} does not ask for sign-in."));
    };
    let pending = manthan_mcp::oauth::begin_sign_in(&http, &url, &challenge, oauth.as_ref())
        .await
        .map_err(mcp_err)?;
    show(pending.authorize_url());
    pending
        .finish(&CredentialStore::in_home(home.root()), timeout)
        .await
        .map_err(mcp_err)?;
    Ok(format!(
        "Signed in to {name}. The next turn connects with the new token."
    ))
}

/// The servers of a session before they connect: each configured one waiting for the first
/// message, each skipped one with why.
pub fn initial_states(setup: &McpSetup) -> Vec<McpServerStatus> {
    let mut out: Vec<McpServerStatus> = setup
        .servers
        .iter()
        .map(|s| McpServerStatus {
            name: s.name.clone(),
            scope: scope_name(s.scope).to_owned(),
            state: McpServerState::Starting,
            tools: 0,
            message: Some("connects with the first message".into()),
        })
        .collect();
    out.extend(setup.skipped.iter().map(|s| McpServerStatus {
        name: s.server.name.clone(),
        scope: scope_name(s.server.scope).to_owned(),
        state: McpServerState::Disabled,
        tools: 0,
        message: Some(s.reason.to_string()),
    }));
    out
}

/// The `/mcp` panel: every server with its state, tools and message. `live` holds what the
/// session reported (it wins over `initial` for the same name).
pub fn panel_lines(
    enabled: bool,
    initial: &[McpServerStatus],
    live: &BTreeMap<String, McpServerStatus>,
) -> Vec<String> {
    if !enabled {
        return vec![
            "MCP is off: set [mcp] enabled = true in config.toml, then add servers with \
             `manthan mcp add`."
                .into(),
        ];
    }
    let mut all: BTreeMap<String, McpServerStatus> = initial
        .iter()
        .map(|s| (s.name.clone(), s.clone()))
        .collect();
    for (k, v) in live {
        all.insert(k.clone(), v.clone());
    }
    if all.is_empty() {
        return vec!["No MCP servers. Add one with `manthan mcp add <name> -- <command>`.".into()];
    }
    let width = all.keys().map(|k| k.chars().count()).max().unwrap_or(0);
    let scope_width = all
        .values()
        .map(|s| s.scope.chars().count() + 2)
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    let mut needs_auth = Vec::new();
    for s in all.values() {
        let state = match s.state {
            McpServerState::Ready => format!(
                "ready, {} tool{}",
                s.tools,
                if s.tools == 1 { "" } else { "s" }
            ),
            McpServerState::Starting => "starting".to_owned(),
            McpServerState::NeedsAuth => {
                needs_auth.push(s.name.clone());
                "needs sign-in".to_owned()
            }
            McpServerState::Failed => "failed".to_owned(),
            McpServerState::Disabled => "disabled".to_owned(),
            _ => "unknown".to_owned(),
        };
        let mark = match s.state {
            McpServerState::Ready => "●",
            McpServerState::Failed => "✗",
            McpServerState::NeedsAuth => "!",
            _ => "○",
        };
        let scope = format!("[{}]", s.scope);
        let mut row = format!("{mark} {:<width$}  {scope:<scope_width$}  {state}", s.name);
        if let Some(m) = &s.message
            && s.state != McpServerState::Ready
        {
            row.push_str(": ");
            row.push_str(m);
        }
        lines.push(row);
    }
    lines.push(String::new());
    if needs_auth.is_empty() {
        lines.push("Tools are named mcp__<server>__<tool>; /permissions rules match them.".into());
    } else {
        lines.push(format!(
            "Sign in with /mcp login {} (opens the address to visit).",
            needs_auth[0]
        ));
    }
    lines
}

#[cfg(test)]
mod client_server_tests {
    use super::*;
    use manthan_mcp::ScopedServer;

    fn server(name: &str, command: &str) -> ScopedServer {
        ScopedServer {
            name: name.to_owned(),
            scope: McpScope::Local,
            config: McpServerConfig::Stdio {
                command: command.to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
                cwd: None,
            },
        }
    }

    #[test]
    fn editor_servers_obey_the_lists_and_replace_by_name() {
        let mut servers = vec![server("docs", "configured"), server("git", "configured")];
        let mut skipped = Vec::new();
        let policy = ServerPolicy {
            denied: vec!["evil".to_owned()],
            ..ServerPolicy::default()
        };
        merge_client_servers(
            &mut servers,
            &mut skipped,
            vec![
                server("docs", "from-editor"),
                server("evil", "x"),
                server("new", "y"),
            ],
            &policy,
        );
        let names: Vec<(&str, &McpServerConfig)> = servers
            .iter()
            .map(|s| (s.name.as_str(), &s.config))
            .collect();
        assert_eq!(names.len(), 3);
        assert_eq!(names[0].0, "git");
        assert!(
            matches!(names[1], ("docs", McpServerConfig::Stdio { command, .. }) if command == "from-editor")
        );
        assert_eq!(names[2].0, "new");
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].server.name, "evil");
        assert_eq!(skipped[0].reason, manthan_mcp::load::SkipReason::NotAllowed);

        let mut servers = Vec::new();
        let mut skipped = Vec::new();
        let only = ServerPolicy {
            allowed: Some(vec!["fs".to_owned()]),
            ..ServerPolicy::default()
        };
        merge_client_servers(
            &mut servers,
            &mut skipped,
            vec![server("fs", "a"), server("other", "b")],
            &only,
        );
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "fs");
        assert_eq!(skipped[0].server.name, "other");
    }
}
