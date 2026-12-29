//! Finding the servers of a session: every scope's file, merged by scope order, with the
//! project's approval rules and the organisation's allow and deny lists applied; and editing
//! the files for `manthan mcp add` and `remove`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{McpError, McpFile, McpScope, McpServerConfig, ScopedServer};

/// Where each scope's file is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpSources {
    /// `managed-mcp.json`, when there is a managed settings directory.
    pub managed: Option<PathBuf>,
    /// `<project>/.manthan/mcp.local.json`.
    pub local: Option<PathBuf>,
    /// `<project>/.manthan/mcp.json`.
    pub project: Option<PathBuf>,
    /// `~/.manthan/mcp.json`.
    pub user: Option<PathBuf>,
    /// One `{"mcpServers": …}` document per enabled plugin.
    pub plugins: Vec<PluginServers>,
}

impl McpSources {
    /// The usual places: `home` is the Manthan home (`~/.manthan`), `project` the project
    /// root, `managed_dir` the directory of the managed settings file.
    #[must_use]
    pub fn standard(home: &Path, project: Option<&Path>, managed_dir: Option<&Path>) -> Self {
        Self {
            managed: managed_dir.map(|d| d.join("managed-mcp.json")),
            local: project.map(|p| p.join(".manthan").join("mcp.local.json")),
            project: project.map(|p| p.join(".manthan").join("mcp.json")),
            user: Some(home.join("mcp.json")),
            plugins: Vec::new(),
        }
    }

    /// The file of an editable scope (`local`, `project`, `user`).
    #[must_use]
    pub fn file(&self, scope: McpScope) -> Option<&Path> {
        match scope {
            McpScope::Local => self.local.as_deref(),
            McpScope::Project => self.project.as_deref(),
            McpScope::User => self.user.as_deref(),
            McpScope::Managed => self.managed.as_deref(),
            McpScope::Plugin => None,
        }
    }
}

/// A plugin's servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginServers {
    /// The plugin's id.
    pub plugin: String,
    /// Its `{"mcpServers": …}` document.
    pub json: String,
}

/// The rules that decide which servers may start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerPolicy {
    /// The project folder is trusted (project servers need it).
    pub trusted: bool,
    /// `enableAllProjectMcpServers`.
    pub enable_all_project: bool,
    /// `enabledMcpjsonServers`.
    pub enabled_project: Vec<String>,
    /// `disabledMcpjsonServers`.
    pub disabled_project: Vec<String>,
    /// `allowedMcpServers` and the org allow list (`None` or empty: no limit).
    pub allowed: Option<Vec<String>>,
    /// `deniedMcpServers` and the org deny list.
    pub denied: Vec<String>,
}

/// Why a server does not start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkipReason {
    /// A project server the user has not approved yet.
    NeedsApproval,
    /// A project server the user turned off (`disabledMcpjsonServers`).
    Disabled,
    /// The project folder is not trusted.
    Untrusted,
    /// The organisation or a settings file does not allow it.
    NotAllowed,
    /// A server of the same name in an earlier scope wins.
    Shadowed(McpScope),
}

impl std::fmt::Display for SkipReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedsApproval => f.write_str("waiting for your approval (run /mcp)"),
            Self::Disabled => f.write_str("turned off in your settings"),
            Self::Untrusted => f.write_str("the project folder is not trusted"),
            Self::NotAllowed => f.write_str("not allowed by policy"),
            Self::Shadowed(scope) => {
                write!(f, "a {} server of the same name wins", scope_name(*scope))
            }
        }
    }
}

/// A server that does not start, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedServer {
    /// The server.
    pub server: ScopedServer,
    /// Why.
    pub reason: SkipReason,
}

/// The servers of a session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadedServers {
    /// The servers to connect, in scope order then by name.
    pub servers: Vec<ScopedServer>,
    /// Servers that do not start.
    pub skipped: Vec<SkippedServer>,
    /// Files that could not be read or parsed.
    pub warnings: Vec<String>,
}

/// The lower-case name of a scope, as shown and stored in `McpServerStatus::scope`.
#[must_use]
pub fn scope_name(scope: McpScope) -> &'static str {
    match scope {
        McpScope::Managed => "managed",
        McpScope::Local => "local",
        McpScope::Project => "project",
        McpScope::User => "user",
        McpScope::Plugin => "plugin",
    }
}

/// Reads one file: `Ok(None)` when it does not exist.
pub fn read_file(path: &Path) -> Result<Option<McpFile>, McpError> {
    match std::fs::read_to_string(path) {
        Ok(text) => McpFile::parse(&text)
            .map(Some)
            .map_err(|e| McpError::Config(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(McpError::Config(format!("{}: {e}", path.display()))),
    }
}

/// Every scope's servers, merged: on a name clash the first scope in the order managed, local,
/// project, user, plugin wins. A file that fails to parse is a warning; the others still load.
#[must_use]
pub fn load(sources: &McpSources, policy: &ServerPolicy) -> LoadedServers {
    let mut out = LoadedServers::default();
    let mut all: Vec<ScopedServer> = Vec::new();
    let add_file = |scope: McpScope, file: McpFile, all: &mut Vec<ScopedServer>| {
        for (name, config) in file.mcp_servers {
            all.push(ScopedServer {
                name,
                scope,
                config,
            });
        }
    };
    for scope in [
        McpScope::Managed,
        McpScope::Local,
        McpScope::Project,
        McpScope::User,
    ] {
        let Some(path) = sources.file(scope) else {
            continue;
        };
        match read_file(path) {
            Ok(Some(file)) => add_file(scope, file, &mut all),
            Ok(None) => {}
            Err(e) => out.warnings.push(e.to_string()),
        }
    }
    for plugin in &sources.plugins {
        match McpFile::parse(&plugin.json) {
            Ok(file) => add_file(McpScope::Plugin, file, &mut all),
            Err(e) => out
                .warnings
                .push(format!("MCP servers of plugin {}: {e}", plugin.plugin)),
        }
    }
    // Stable: scope order first (as read), then each scope's names in order.
    let mut winners = std::collections::BTreeMap::<String, McpScope>::new();
    for server in all {
        if let Some(scope) = winners.get(&server.name) {
            let reason = SkipReason::Shadowed(*scope);
            out.skipped.push(SkippedServer { server, reason });
            continue;
        }
        if let Some(reason) = check(&server, policy) {
            out.skipped.push(SkippedServer { server, reason });
            continue;
        }
        winners.insert(server.name.clone(), server.scope);
        out.servers.push(server);
    }
    out
}

fn check(server: &ScopedServer, policy: &ServerPolicy) -> Option<SkipReason> {
    let name = &server.name;
    // Managed servers are always on; everyone else answers to the allow and deny lists.
    if server.scope != McpScope::Managed {
        if policy.denied.iter().any(|d| d == name) {
            return Some(SkipReason::NotAllowed);
        }
        if let Some(allowed) = &policy.allowed
            && !allowed.is_empty()
            && !allowed.iter().any(|a| a == name)
        {
            return Some(SkipReason::NotAllowed);
        }
    }
    if server.scope == McpScope::Project {
        if !policy.trusted {
            return Some(SkipReason::Untrusted);
        }
        if policy.disabled_project.iter().any(|d| d == name) {
            return Some(SkipReason::Disabled);
        }
        if !policy.enable_all_project && !policy.enabled_project.iter().any(|e| e == name) {
            return Some(SkipReason::NeedsApproval);
        }
    }
    None
}

/// Adds or replaces `name` in the file at `path` (created with its folder when missing).
/// Other servers and their order are kept. Fails when `name` exists and `replace` is false.
pub fn add_server(
    path: &Path,
    name: &str,
    config: McpServerConfig,
    replace: bool,
) -> Result<(), McpError> {
    if !crate::names::valid_server_name(name) {
        return Err(McpError::Config(format!(
            "server name {name:?}: use letters, digits, '-' and '_' (no \"__\")"
        )));
    }
    let mut file = read_file(path)?.unwrap_or_default();
    if file.mcp_servers.contains_key(name) && !replace {
        return Err(McpError::Config(format!(
            "a server named {name} is already in {}",
            path.display()
        )));
    }
    file.mcp_servers.insert(name.to_owned(), config);
    write_file(path, &file)
}

/// Removes `name` from the file at `path`; `Ok(false)` when it was not there.
pub fn remove_server(path: &Path, name: &str) -> Result<bool, McpError> {
    let Some(mut file) = read_file(path)? else {
        return Ok(false);
    };
    if file.mcp_servers.remove(name).is_none() {
        return Ok(false);
    }
    write_file(path, &file)?;
    Ok(true)
}

fn write_file(path: &Path, file: &McpFile) -> Result<(), McpError> {
    let io = |e: std::io::Error| McpError::Config(format!("{}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    let mut text =
        serde_json::to_string_pretty(file).map_err(|e| McpError::Config(e.to_string()))?;
    text.push('\n');
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(io)?;
    std::fs::rename(&tmp, path).map_err(io)
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn names(servers: &[ScopedServer]) -> Vec<(String, McpScope)> {
        servers.iter().map(|s| (s.name.clone(), s.scope)).collect()
    }

    #[test]
    fn scopes_merge_in_order_and_policy_applies() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let sources = McpSources {
            managed: Some(write(
                d,
                "managed.json",
                r#"{"mcpServers":{"corp":{"command":"corp"},"denied":{"command":"x"}}}"#,
            )),
            local: Some(write(
                d,
                "local.json",
                r#"{"mcpServers":{"fs":{"command":"fs-local"}}}"#,
            )),
            project: Some(write(
                d,
                "project.json",
                r#"{"mcpServers":{"fs":{"command":"fs"},"approved":{"command":"a"},"pending":{"command":"p"},"off":{"command":"o"}}}"#,
            )),
            user: Some(write(
                d,
                "user.json",
                r#"{"mcpServers":{"corp":{"command":"mine"},"mine":{"url":"http://127.0.0.1:1/mcp"}}}"#,
            )),
            plugins: vec![
                PluginServers {
                    plugin: "tools@market".into(),
                    json: r#"{"mcpServers":{"plug":{"command":"p"}}}"#.into(),
                },
                PluginServers {
                    plugin: "broken@market".into(),
                    json: "{".into(),
                },
            ],
        };
        let policy = ServerPolicy {
            trusted: true,
            enabled_project: vec!["approved".into(), "off".into()],
            disabled_project: vec!["off".into()],
            denied: vec!["denied".into()],
            ..ServerPolicy::default()
        };
        let loaded = load(&sources, &policy);
        assert_eq!(
            names(&loaded.servers),
            [
                ("corp".into(), McpScope::Managed),
                ("denied".into(), McpScope::Managed),
                ("fs".into(), McpScope::Local),
                ("approved".into(), McpScope::Project),
                ("mine".into(), McpScope::User),
                ("plug".into(), McpScope::Plugin),
            ]
        );
        let skipped: Vec<_> = loaded
            .skipped
            .iter()
            .map(|s| (s.server.name.as_str(), s.reason.clone()))
            .collect();
        assert!(skipped.contains(&("fs", SkipReason::Shadowed(McpScope::Local))));
        assert!(skipped.contains(&("pending", SkipReason::NeedsApproval)));
        assert!(skipped.contains(&("off", SkipReason::Disabled)));
        assert!(skipped.contains(&("corp", SkipReason::Shadowed(McpScope::Managed))));
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains("broken@market"));

        let untrusted = load(
            &sources,
            &ServerPolicy {
                trusted: false,
                enable_all_project: true,
                ..policy.clone()
            },
        );
        assert!(
            untrusted
                .skipped
                .iter()
                .any(|s| s.server.name == "approved" && s.reason == SkipReason::Untrusted)
        );

        let allow_only = load(
            &sources,
            &ServerPolicy {
                allowed: Some(vec!["mine".into()]),
                ..policy
            },
        );
        assert_eq!(
            names(&allow_only.servers),
            [
                ("corp".into(), McpScope::Managed),
                ("denied".into(), McpScope::Managed),
                ("mine".into(), McpScope::User)
            ]
        );
    }

    #[test]
    fn bad_and_missing_files_are_reported_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let sources = McpSources {
            user: Some(write(
                dir.path(),
                "user.json",
                r#"{"mcpServers":{"bad name":{"command":"x"}}}"#,
            )),
            project: Some(dir.path().join("missing.json")),
            ..McpSources::default()
        };
        let loaded = load(&sources, &ServerPolicy::default());
        assert!(loaded.servers.is_empty());
        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert!(loaded.warnings[0].contains("user.json"));
    }

    #[test]
    fn add_and_remove_keep_other_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("mcp.json");
        let stdio = |c: &str| McpServerConfig::Stdio {
            command: c.into(),
            args: vec![],
            env: std::collections::BTreeMap::default(),
            cwd: None,
        };
        add_server(&path, "a", stdio("one"), false).unwrap();
        add_server(&path, "b", stdio("two"), false).unwrap();
        let err = add_server(&path, "a", stdio("again"), false).unwrap_err();
        assert!(err.to_string().contains("already"));
        add_server(&path, "a", stdio("three"), true).unwrap();
        assert!(add_server(&path, "x__y", stdio("bad"), false).is_err());
        let file = read_file(&path).unwrap().unwrap();
        assert_eq!(file.mcp_servers["a"], stdio("three"));
        assert!(remove_server(&path, "a").unwrap());
        assert!(!remove_server(&path, "a").unwrap());
        assert!(!remove_server(&dir.path().join("none.json"), "a").unwrap());
        let file = read_file(&path).unwrap().unwrap();
        assert_eq!(file.mcp_servers.keys().collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn standard_places() {
        let s = McpSources::standard(
            Path::new("/h"),
            Some(Path::new("/p")),
            Some(Path::new("/m")),
        );
        assert_eq!(s.file(McpScope::User).unwrap(), Path::new("/h/mcp.json"));
        assert_eq!(
            s.file(McpScope::Project).unwrap(),
            Path::new("/p/.manthan/mcp.json")
        );
        assert_eq!(
            s.file(McpScope::Local).unwrap(),
            Path::new("/p/.manthan/mcp.local.json")
        );
        assert_eq!(
            s.file(McpScope::Managed).unwrap(),
            Path::new("/m/managed-mcp.json")
        );
        assert!(s.file(McpScope::Plugin).is_none());
        assert_eq!(
            SkipReason::Shadowed(McpScope::User).to_string(),
            "a user server of the same name wins"
        );
    }
}
