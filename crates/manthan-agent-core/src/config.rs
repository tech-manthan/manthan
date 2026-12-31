//! `~/.manthan/config.toml`. The CLI loads it (file, then `MANTHAN_CLI_*` env, then flags).

use std::collections::BTreeMap;
use std::path::PathBuf;

use manthan_agent_protocol::ModelRef;
use manthan_extensibility::{CommandsConfig, HooksConfig, PluginsConfig, SkillsConfig};
use manthan_mcp::McpConfig;
use manthan_media::MediaConfig;
pub use manthan_permissions::PermissionsConfig;
use manthan_providers::{ProviderConfig, ReasoningEffort};
use manthan_sandbox::SandboxConfig;
use manthan_tools::ToolsConfig;
use serde::{Deserialize, Serialize};
use url::Url;

/// The agent's configuration file. Unknown keys are an error.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    /// Model for new sessions (`None`: the user must pick one, `manthan login` sets it).
    pub model: Option<ModelRef>,
    /// Manthan Server this CLI logs in to.
    pub server: ServerConfig,
    /// Providers by name.
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Context and compaction.
    pub context: ContextConfig,
    /// Tool limits.
    pub tools: ToolsConfig,
    /// The agent loop.
    pub agent: LoopConfig,
    /// Session store.
    pub store: StoreConfig,
    /// Terminal UI.
    pub ui: UiConfig,
    /// The OS sandbox.
    pub sandbox: SandboxConfig,
    /// MCP servers.
    pub mcp: McpConfig,
    /// Hooks.
    pub hooks: HooksConfig,
    /// Skills.
    pub skills: SkillsConfig,
    /// Custom slash commands.
    pub commands: CommandsConfig,
    /// Plugins.
    pub plugins: PluginsConfig,
    /// Subagents and background tasks.
    pub subagents: SubagentsConfig,
    /// Checkpoints and rewind.
    pub checkpoints: CheckpointsConfig,
    /// Auto-memory and semantic recall.
    pub memory: MemoryConfig,
    /// Images, documents, audio and video.
    pub media: MediaConfig,
    /// The app-server.
    pub app_server: AppServerConfig,
    /// Permissions: the audit log and auto mode.
    pub permissions: PermissionsConfig,
}

/// `[subagents]`: the subagent tool, background tasks and scheduled runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // independent switches, one per setting
pub struct SubagentsConfig {
    /// Offer the subagent tool and custom agents. Off by default.
    pub enabled: bool,
    /// Most subagents running at once per session.
    pub max_parallel: u32,
    /// Most nesting (a subagent starting a subagent); 1 = subagents cannot start more.
    pub max_depth: u32,
    /// Most model calls of one subagent run.
    pub max_steps: u32,
    /// Allow worktree isolation (`git worktree add` under the Manthan home).
    pub worktrees: bool,
    /// Background shell commands and the monitor tool.
    pub background_tasks: bool,
    /// Most background tasks alive per session.
    pub max_background_tasks: u32,
    /// Scheduled and recurring prompts (`/loop`).
    pub scheduled_tasks: bool,
}

impl Default for SubagentsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_parallel: 4,
            max_depth: 1,
            max_steps: 100,
            worktrees: true,
            background_tasks: false,
            max_background_tasks: 8,
            scheduled_tasks: false,
        }
    }
}

/// `[checkpoints]`: shadow-git snapshots per turn for `/rewind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CheckpointsConfig {
    /// Take checkpoints. Off by default.
    pub enabled: bool,
    /// Checkpoints kept per session (oldest dropped first).
    pub keep: u32,
    /// Skip files larger than this, in bytes (they are listed as not restorable).
    pub max_file_bytes: u64,
}

impl Default for CheckpointsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            keep: 100,
            max_file_bytes: 10 * 1024 * 1024,
        }
    }
}

/// `[memory]`: what the agent remembers across sessions besides `AGENTS.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryConfig {
    /// The auto-memory directory (`~/.manthan/projects/<key>/memory/` with `MEMORY.md`), and
    /// the tool that writes it. Off by default.
    pub auto_memory: bool,
    /// Largest `MEMORY.md` index kept in the prompt, in bytes.
    pub index_max_bytes: u64,
    /// Org memory pushed by Manthan Server (managed settings).
    pub org_memory: bool,
    /// Semantic recall over memory and docs through the server's embeddings. Off by default.
    pub semantic_recall: bool,
    /// Embedding model, `<provider>/<model>` (`None`: no recall).
    pub embedding_model: Option<String>,
    /// Directories (relative to the project root, or absolute) whose Markdown files recall
    /// searches besides the auto-memory entries.
    pub recall_dirs: Vec<PathBuf>,
    /// Most chunks attached to one message.
    pub recall_top_k: u32,
    /// Least cosine similarity, in percent, for a chunk to be attached.
    pub recall_min_similarity: u8,
    /// Most files recall reads.
    pub recall_max_files: u32,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            auto_memory: false,
            index_max_bytes: 25 * 1024,
            org_memory: false,
            semantic_recall: false,
            embedding_model: None,
            recall_dirs: Vec::new(),
            recall_top_k: 3,
            recall_min_similarity: 30,
            recall_max_files: 200,
        }
    }
}

/// `[app_server]`: `manthan app-server`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppServerConfig {
    /// Allow `manthan app-server` at all. Off by default.
    pub enabled: bool,
    /// Allow WebSocket listening (loopback only; a token from the Manthan home is required).
    pub websocket: bool,
    /// Allow a unix socket (or named pipe) listener.
    pub local_socket: bool,
    /// Most open threads per connection.
    pub max_threads_per_connection: u32,
    /// Events buffered per connection before the slowest client is cut off.
    pub max_queued_events: u32,
}

impl Default for AppServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            websocket: false,
            local_socket: true,
            max_threads_per_connection: 16,
            max_queued_events: 10_000,
        }
    }
}

/// `[agent]`: the loop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoopConfig {
    /// Most model calls in one turn; the turn ends with a warning after that.
    pub max_steps: u32,
    /// Extra attempts of a model call whose stream broke (the connection dropped, the stream
    /// stalled, the server sent an overload error inside it) before anything of it was shown.
    /// `None` (the default): the provider's `max_retries`, so that one setting counts every
    /// retry and `max_retries = 0` means none at all. Failures before a stream starts (429,
    /// 5xx, a refused connection) are retried by the provider alone, never again here. A
    /// stream the client cannot read (a bad chunk) is not retried.
    pub stream_retries: Option<u32>,
    /// Wait before the first retry of a broken stream, in milliseconds; doubles per attempt.
    pub retry_backoff_ms: u64,
    /// Output cap per model call (`None`: the model's own).
    pub max_output_tokens: Option<u64>,
    /// Reasoning effort for models that reason (`None`: the provider default).
    pub reasoning: Option<ReasoningEffort>,
    /// Run the read-only calls of one response in parallel (`false`: one after another).
    pub parallel_reads: bool,
    /// Summarise older turns automatically above `context.compact_percent`.
    pub auto_compact: bool,
    /// After an interrupt, wait this long (milliseconds) for a running tool to stop before
    /// giving up on it.
    pub cancel_grace_ms: u64,
}

impl Default for LoopConfig {
    fn default() -> Self {
        Self {
            max_steps: 200,
            stream_retries: None,
            retry_backoff_ms: 1_000,
            max_output_tokens: None,
            reasoning: None,
            parallel_reads: true,
            auto_compact: true,
            cancel_grace_ms: 2_000,
        }
    }
}

/// `[store]`: sessions and transcripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StoreConfig {
    /// `fsync` each transcript append (`false`: survives a crash of the process, not of the
    /// machine).
    pub sync_transcripts: bool,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            sync_transcripts: true,
        }
    }
}

/// `[server]`: the Manthan Server for `manthan login` and client-visible flags.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// The server's `public_url` (`manthan login <url>` writes it). No default.
    pub url: Option<Url>,
    /// Refresh client-visible flags this often, in seconds.
    pub flags_refresh_secs: u64,
}

/// `[context]`: thresholds are percentages of the model's context window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextConfig {
    /// Above this, drop old tool outputs (keep their handles).
    pub micro_compact_percent: u8,
    /// Above this, summarise older turns.
    pub compact_percent: u8,
    /// Tokens kept free for the answer.
    pub reserve_output_tokens: u64,
    /// Recent turns never compacted.
    pub keep_recent_turns: u32,
    /// Most `@path` import depth in memory files.
    pub max_import_depth: u32,
    /// Largest memory file (with its imports expanded), in bytes.
    pub max_memory_bytes: u64,
    /// Output cap of the compaction summary, in tokens.
    pub summary_max_tokens: u64,
    /// Load a directory's `AGENTS.md` when a tool first touches a file in it.
    pub directory_memory: bool,
    /// Micro-compaction also shortens long text inside old file-writing tool calls (the
    /// content of a `write`, the strings of an `edit`). Off by default.
    pub micro_compact_inputs: bool,
    /// Send only the latest model step's reasoning back to the model; earlier steps of the
    /// turn keep their text and tool calls but lose their reasoning. Helps thinking models in
    /// a small window, whose old reasoning would crowd out the next answer. Off by default.
    pub reasoning_last_step_only: bool,
    /// Thresholds per model, keyed `<provider>/<model>` or `<model>` (the first wins): a
    /// small window can compact earlier and keep fewer turns than a large one.
    pub models: BTreeMap<String, ContextOverrides>,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            micro_compact_percent: 60,
            compact_percent: 85,
            reserve_output_tokens: 4_096,
            keep_recent_turns: 2,
            max_import_depth: 5,
            max_memory_bytes: 128 * 1024,
            summary_max_tokens: 2_048,
            directory_memory: true,
            micro_compact_inputs: false,
            reasoning_last_step_only: false,
            models: BTreeMap::new(),
        }
    }
}

/// `[context.models."<provider>/<model>"]`: compaction settings for one model; every key
/// left out keeps the `[context]` value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextOverrides {
    /// Above this, drop old tool outputs.
    pub micro_compact_percent: Option<u8>,
    /// Above this, summarise older turns.
    pub compact_percent: Option<u8>,
    /// Tokens kept free for the answer.
    pub reserve_output_tokens: Option<u64>,
    /// Recent turns never compacted.
    pub keep_recent_turns: Option<u32>,
    /// Output cap of the compaction summary.
    pub summary_max_tokens: Option<u64>,
}

/// `[ui]`: terminal UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // independent switches, one per setting
pub struct UiConfig {
    /// Show reasoning text.
    pub show_reasoning: bool,
    /// Colours (`false`: plain text, also when `NO_COLOR` is set).
    pub color: bool,
    /// The suggestions menu: `/` lists the commands, and `/model `, `/mode ` and `/resume `
    /// list their arguments.
    pub suggestions: bool,
    /// `@` suggests project files (ignore files respected).
    pub file_suggestions: bool,
    /// Most files indexed for `@` suggestions, so huge repositories stay responsive.
    pub file_index_limit: u64,
    /// Shift+Tab cycles the permission mode (default, accept-edits, plan; never bypass).
    pub mode_cycle: bool,
    /// Keep input history across sessions, per project, in the Manthan home. Lines that look
    /// like they hold a key or token are never saved.
    pub save_history: bool,
    /// Most history entries kept per project.
    pub history_size: u64,
    /// Shift+Enter and a trailing `\` before Enter insert a new line (Alt+Enter and Ctrl+J
    /// always do).
    pub multiline: bool,
    /// A paste of at least this many lines is shown collapsed as `[pasted N lines]` (and sent
    /// in full). `0`: never collapse.
    pub paste_collapse_lines: u64,
    /// An approval question takes its answer keys (`y`, `s`, `a`, `n`, `d`, `e`, Esc) only
    /// once the keyboard has been quiet this many milliseconds since it opened, so letters
    /// typed into the input as it appears are not taken as an answer. `0`: at once.
    pub approval_key_delay_ms: u64,
    /// `!command` runs a shell command through the `bash` tool and the permission rules; the
    /// output goes to the model with the next message.
    pub shell_mode: bool,
    /// The `/init` command (write the project instructions file).
    pub init_command: bool,
    /// The `/context` command (context used against the model's window).
    pub context_command: bool,
    /// The `/status` command (server, login, model, mode, session, settings sources).
    pub status_command: bool,
    /// The `/cost` (`/usage`) command (this session's tokens, the plan's limits and today's use).
    pub cost_command: bool,
    /// The `/doctor` command (checks the server, the login, the model, the config and git).
    pub doctor_command: bool,
    /// The `/config` (`/settings`) command (effective settings; `/config set` writes `[ui]` keys).
    pub config_command: bool,
    /// The `/export` command (writes the conversation as Markdown).
    pub export_command: bool,
    /// The `/copy` command (copies the last answer to the clipboard through the terminal).
    pub copy_command: bool,
    /// The `/diff` command (the project's uncommitted changes).
    pub diff_command: bool,
    /// The `/review` command (asks the agent to review changes).
    pub review_command: bool,
    /// The `/memory` command (opens `AGENTS.md` in the editor).
    pub memory_command: bool,
    /// The `/rename` command (names the session).
    pub rename_command: bool,
    /// The `/rewind` command (lists checkpoints, rewinds to one).
    pub rewind_command: bool,
    /// The `/login` and `/logout` commands.
    pub login_command: bool,
    /// The `/mcp` command (MCP server states, sign-in).
    pub mcp_command: bool,
    /// The `/sandbox` command (the OS sandbox of the session).
    pub sandbox_command: bool,
    /// Esc twice on an empty input opens the checkpoint picker (checkpoints need
    /// `[checkpoints] enabled`).
    pub double_esc_rewind: bool,
    /// A message that starts with `#` adds its text as a line to the project memory file
    /// (`AGENTS.md`) instead of going to the model.
    pub memory_shortcut: bool,
    /// A live panel with the plan (the agent's todo list) above the input; Ctrl+T hides it.
    pub todo_panel: bool,
    /// Tool output is folded to one line under each call; Ctrl+O shows it in full (with the
    /// thinking).
    pub collapse_tool_output: bool,
    /// Syntax colours in diffs, chosen by the file's extension.
    pub syntax_highlight: bool,
    /// The project's git branch in the status line.
    pub status_git_branch: bool,
    /// What is left of the plan's quota in the status line (read from the server at start and
    /// after each turn).
    pub status_quota: bool,
    /// A shell command whose first output line is shown as the status line; it gets the
    /// session state as JSON on standard input. Empty: the built-in status line. The settings
    /// key `statusLine` wins.
    pub status_line_command: String,
    /// Run the status line command at most this often, in milliseconds.
    pub status_line_refresh_ms: u64,
    /// Images: Ctrl+V pastes an image from the clipboard, and a pasted or dragged-in image
    /// path becomes an image chip; another dragged-in file becomes an `@` mention.
    pub paste_images: bool,
    /// Vim keys in the input (Esc to normal mode, `i` to insert).
    pub vim_mode: bool,
    /// Read key bindings from `keybindings.json` in the Manthan home.
    pub keybindings: bool,
    /// Colours: `dark`, `light` or `high-contrast`.
    pub theme: UiTheme,
    /// When a turn that took at least this many seconds ends, ring the terminal bell and send
    /// a desktop notification through the terminal. `0`: never.
    pub notify_after_secs: u64,
}

/// `ui.theme`: the colour set of the terminal UI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UiTheme {
    /// Light text on a dark background.
    #[default]
    Dark,
    /// Dark text on a light background.
    Light,
    /// Strong colours and no dim text.
    HighContrast,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            show_reasoning: false,
            color: true,
            suggestions: true,
            file_suggestions: true,
            file_index_limit: 20_000,
            mode_cycle: true,
            save_history: true,
            history_size: 1000,
            multiline: true,
            paste_collapse_lines: 10,
            approval_key_delay_ms: 500,
            shell_mode: true,
            init_command: true,
            context_command: true,
            status_command: true,
            cost_command: true,
            doctor_command: true,
            config_command: true,
            export_command: true,
            copy_command: true,
            diff_command: true,
            review_command: true,
            memory_command: true,
            rename_command: true,
            rewind_command: true,
            login_command: true,
            mcp_command: true,
            sandbox_command: true,
            double_esc_rewind: false,
            memory_shortcut: false,
            todo_panel: false,
            collapse_tool_output: false,
            syntax_highlight: false,
            status_git_branch: false,
            status_quota: false,
            status_line_command: String::new(),
            status_line_refresh_ms: 1000,
            paste_images: false,
            vim_mode: false,
            keybindings: false,
            theme: UiTheme::Dark,
            notify_after_secs: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_store_and_unknown_keys_fail() {
        let config = AgentConfig::default();
        assert_eq!(
            config.context.max_memory_bytes,
            manthan_store::DEFAULT_MAX_MEMORY_BYTES as u64
        );
        assert!(config.store.sync_transcripts);
        assert_eq!(config.context.compact_percent, 85);

        let parsed: AgentConfig = serde_json::from_value(serde_json::json!({
            "context": {"max_memory_bytes": 1024, "compact_percent": 70},
            "store": {"sync_transcripts": false},
            "agent": {"max_steps": 5, "reasoning": "high"},
        }))
        .unwrap();
        assert_eq!(parsed.context.max_memory_bytes, 1024);
        assert_eq!(parsed.context.compact_percent, 70);
        assert!(!parsed.store.sync_transcripts);
        assert_eq!(parsed.agent.max_steps, 5);
        assert_eq!(parsed.agent.reasoning, Some(ReasoningEffort::High));
        let bogus = serde_json::json!({"agent": {"bogus": 1}});
        assert!(serde_json::from_value::<AgentConfig>(bogus).is_err());
    }

    #[test]
    fn new_capabilities_are_off_by_default() {
        let c = AgentConfig::default();
        assert!(!c.sandbox.enabled);
        assert!(!c.mcp.enabled);
        assert!(!c.hooks.enabled);
        assert!(!c.skills.enabled);
        assert!(!c.commands.enabled);
        assert!(!c.plugins.enabled);
        assert!(!c.subagents.enabled && !c.subagents.background_tasks);
        assert!(!c.checkpoints.enabled);
        assert!(!c.memory.auto_memory && !c.memory.semantic_recall);
        assert!(!c.media.enabled);
        assert!(!c.app_server.enabled);
        assert!(!c.permissions.auto_mode && c.permissions.audit);
        let ui = &c.ui;
        assert!(
            !ui.double_esc_rewind
                && !ui.memory_shortcut
                && !ui.todo_panel
                && !ui.collapse_tool_output
                && !ui.syntax_highlight
                && !ui.status_git_branch
                && !ui.status_quota
                && ui.status_line_command.is_empty()
                && !ui.paste_images
                && !ui.vim_mode
                && !ui.keybindings
                && ui.notify_after_secs == 0
        );
        assert_eq!(ui.theme, UiTheme::Dark);
        let on: AgentConfig = serde_json::from_value(serde_json::json!({
            "sandbox": {"enabled": true},
            "mcp": {"enabled": true, "deferred_tools_threshold": 10},
            "app_server": {"enabled": true},
            "permissions": {"auto_mode": true, "audit": false},
        }))
        .unwrap();
        assert!(on.sandbox.enabled && on.mcp.enabled && on.app_server.enabled);
        assert!(on.permissions.auto_mode && !on.permissions.audit);
        assert!(
            serde_json::from_value::<AgentConfig>(serde_json::json!({"hooks": {"bogus": 1}}))
                .is_err()
        );
    }
}
