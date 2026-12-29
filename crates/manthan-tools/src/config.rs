//! `[tools]` in `~/.manthan/config.toml`.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Tool settings. Every limit is configurable; the defaults suit a 16–32k-context local model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // config switches, one per tool
pub struct ToolsConfig {
    /// Lines `read` returns without an explicit limit.
    pub read_default_lines: u64,
    /// Characters per line before `read` cuts it.
    pub read_max_line_chars: u64,
    /// Output above this many bytes is spilled to a file.
    pub max_output_bytes: u64,
    /// Lines kept from the start of a spilled output.
    pub head_lines: u64,
    /// Lines kept from the end of a spilled output.
    pub tail_lines: u64,
    /// Default `bash` timeout, in seconds.
    pub bash_timeout_secs: u64,
    /// Largest `bash` timeout the model may ask for, in seconds.
    pub bash_max_timeout_secs: u64,
    /// Shell program for `bash` (`None`: `$SHELL`, else `/bin/sh`; `cmd.exe` is refused).
    pub shell: Option<String>,
    /// Environment variables the `bash` shell does not inherit from the agent: names or globs
    /// (`MANTHAN_*`), case-sensitive. The defaults keep the agent's own settings and API keys
    /// out of commands; the core adds each provider's `api_key_env`.
    pub bash_env_remove: Vec<String>,
    /// Largest response body `web_fetch` reads, in bytes.
    pub web_fetch_max_bytes: u64,
    /// `web_fetch` may connect to a host name that resolves to a loopback, private,
    /// link-local or other non-public address. Off by default: the permission target shows the
    /// name, not where it points. IP addresses and `localhost` written in the URL are always
    /// allowed (the target shows them as they are).
    pub web_fetch_allow_private_hosts: bool,
    /// `web_fetch` timeout, in seconds.
    pub web_fetch_timeout_secs: u64,
    /// Most matches `grep` and `glob` return.
    pub max_results: u64,
    /// `grep` and `glob` skip files that look like secrets (`.env*`, `*.pem`, SSH keys,
    /// credential files, key chains), as the built-in sensitive-path denies name them.
    pub search_skip_sensitive: bool,
    /// `edit` and `write` refuse a file that changed on disk since this thread last read it.
    pub check_file_changed: bool,
    /// Offer the `web_search` tool (needs a provider: `web_search_url`).
    pub web_search: bool,
    /// Where `web_search` asks: a self-hosted SearXNG, or the Manthan Server's search.
    pub web_search_provider: WebSearchProviderKind,
    /// Base URL of the SearXNG instance (its JSON format must be on), or of the Manthan Server
    /// for the `server` provider. Empty: no provider, the tool is not offered.
    pub web_search_url: String,
    /// Results per search, 1 to 20.
    pub web_search_max_results: u8,
    /// SafeSearch level sent to the provider: 0 off, 1 moderate, 2 strict.
    pub web_search_safe: u8,
    /// Time for one search, in seconds.
    pub web_search_timeout_secs: u64,
    /// Offer the `lsp` tool (diagnostics, definition, references, rename).
    pub lsp: bool,
    /// Language servers by language name (`rust = { command = ["rust-analyzer"], extensions = ["rs"] }`).
    pub lsp_servers: BTreeMap<String, LspServerConfig>,
    /// Time for one language server request (and for its start), in seconds.
    pub lsp_timeout_secs: u64,
    /// Offer the `browser` tool (Chrome DevTools Protocol).
    pub browser: bool,
    /// DevTools endpoint of a running Chrome: `http://127.0.0.1:<port>` (the tool reads
    /// `/json/version`) or the `ws://` URL itself. Empty: the tool is not offered.
    pub browser_cdp_url: String,
    /// Time for one browser action, in seconds.
    pub browser_timeout_secs: u64,
    /// Characters of page text `browser` returns for `read_text`.
    pub browser_max_text_chars: u64,
    /// Offer the `notebook_edit` tool (`.ipynb` cells).
    pub notebook_edit: bool,
    /// Offer the `ask_user` tool (a question to the person at the keyboard).
    pub ask_user: bool,
}

/// The provider behind `web_search`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebSearchProviderKind {
    /// A self-hosted SearXNG at `web_search_url`.
    #[default]
    Searxng,
    /// The Manthan Server the agent signs in to, when it offers search.
    Server,
}

/// One language server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LspServerConfig {
    /// Program and arguments; it speaks LSP over stdin and stdout.
    pub command: Vec<String>,
    /// File extensions it serves, without the dot.
    pub extensions: Vec<String>,
    /// `initializationOptions` sent on start.
    pub initialization_options: Option<serde_json::Value>,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            read_default_lines: 2_000,
            read_max_line_chars: 2_000,
            max_output_bytes: 30_000,
            head_lines: 100,
            tail_lines: 100,
            bash_timeout_secs: 120,
            bash_max_timeout_secs: 600,
            shell: None,
            bash_env_remove: [
                "MANTHAN_*",
                "*_API_KEY",
                "*_API_TOKEN",
                "*_ACCESS_TOKEN",
                "*_SECRET_KEY",
            ]
            .map(str::to_owned)
            .to_vec(),
            web_fetch_max_bytes: 5 * 1024 * 1024,
            web_fetch_allow_private_hosts: false,
            web_fetch_timeout_secs: 30,
            max_results: 500,
            search_skip_sensitive: true,
            check_file_changed: true,
            web_search: false,
            web_search_provider: WebSearchProviderKind::Searxng,
            web_search_url: String::new(),
            web_search_max_results: 5,
            web_search_safe: 1,
            web_search_timeout_secs: 10,
            lsp: false,
            lsp_servers: BTreeMap::new(),
            lsp_timeout_secs: 30,
            browser: false,
            browser_cdp_url: String::new(),
            browser_timeout_secs: 30,
            browser_max_text_chars: 20_000,
            notebook_edit: false,
            ask_user: false,
        }
    }
}

impl ToolsConfig {
    /// Default `bash` timeout.
    pub fn bash_timeout(&self) -> Duration {
        Duration::from_secs(self.bash_timeout_secs)
    }

    /// The language server for `path`, by its extension.
    pub fn lsp_server_for(&self, path: &std::path::Path) -> Option<(&str, &LspServerConfig)> {
        let ext = path.extension()?.to_str()?;
        self.lsp_servers
            .iter()
            .find(|(_, s)| {
                !s.command.is_empty()
                    && s.extensions
                        .iter()
                        .any(|e| e.trim_start_matches('.') == ext)
            })
            .map(|(name, s)| (name.as_str(), s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_tools_are_off_by_default() {
        let c = ToolsConfig::default();
        assert!(!c.web_search && !c.lsp && !c.browser && !c.notebook_edit && !c.ask_user);
        assert!(c.web_search_url.is_empty() && c.browser_cdp_url.is_empty());
        assert!(c.lsp_servers.is_empty());
    }

    #[test]
    fn language_servers_parse_and_match_by_extension() {
        let c: ToolsConfig = serde_json::from_value(serde_json::json!({
            "lsp": true,
            "lsp_servers": {"rust": {"command": ["rust-analyzer"], "extensions": ["rs"]},
                            "empty": {"command": [], "extensions": ["py"]}}
        }))
        .unwrap();
        assert_eq!(
            c.lsp_server_for(std::path::Path::new("src/a.rs"))
                .map(|s| s.0),
            Some("rust")
        );
        assert!(c.lsp_server_for(std::path::Path::new("a.py")).is_none());
        assert!(c.lsp_server_for(std::path::Path::new("Makefile")).is_none());
        let bad = serde_json::from_value::<ToolsConfig>(
            serde_json::json!({"lsp_servers": {"x": {"cmd": []}}}),
        );
        assert!(bad.is_err());
    }
}
