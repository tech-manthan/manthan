//! `[tools]` in `~/.manthan/config.toml`.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Tool settings. Every limit is configurable; the defaults suit a 16–32k-context local model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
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
        }
    }
}

impl ToolsConfig {
    /// Default `bash` timeout.
    pub fn bash_timeout(&self) -> Duration {
        Duration::from_secs(self.bash_timeout_secs)
    }
}
