//! Building the parts from config: the built-in tools (with what must be closed per thread)
//! and the stores, with every setting of `config.toml` applied.

use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::{AgentError, AgentErrorCode, ThreadId, ToolSpec};
use manthan_store::{FsMemoryLoader, JsonlTranscriptStore, ManthanHome, SqliteSessionStore};
use manthan_tools::bash::BashTool;
use manthan_tools::{Tool, ToolsConfig};

use crate::{AgentConfig, prompts};

/// Something that keeps state per thread and must release it when the thread ends (the
/// `bash` tool's shell). The `Tool` trait has no such hook yet (request 104), so the core is
/// given these next to the tools ([`crate::CoreAgent::with_thread_resources`]).
#[async_trait]
pub trait ThreadResource: Send + Sync + 'static {
    /// Releases what `thread` holds.
    async fn close_thread(&self, thread: &ThreadId);
}

#[async_trait]
impl ThreadResource for BashTool {
    async fn close_thread(&self, thread: &ThreadId) {
        self.close(thread).await;
    }
}

/// Tools plus the per-thread resources among them.
pub struct BuiltinTools {
    /// Every built-in tool, in a fixed order.
    pub tools: Vec<Arc<dyn Tool>>,
    /// Closed when a thread shuts down (the `bash` tool).
    pub resources: Vec<Arc<dyn ThreadResource>>,
}

/// The built-in tools from one [`manthan_tools::builtin`] call (so `read`, `write` and `edit`
/// share their changed-file state), with `bash` held concretely so its shells can be closed.
pub fn builtin_tools(config: &AgentConfig) -> BuiltinTools {
    let mut tools = manthan_tools::builtin(Arc::new(config.tools.clone()));
    let bash = Arc::new(BashTool::new());
    let mut resources: Vec<Arc<dyn ThreadResource>> = Vec::new();
    if let Some(slot) = tools.iter_mut().find(|t| t.name() == "bash") {
        *slot = bash.clone();
        resources.push(bash);
    }
    BuiltinTools { tools, resources }
}

/// The tool settings a thread runs with: the configured ones, plus each provider's
/// `api_key_env` in `bash_env_remove`, so no command sees a provider key.
pub fn effective_tools_config(config: &AgentConfig) -> ToolsConfig {
    let mut tools = config.tools.clone();
    for provider in config.providers.values() {
        if let Some(name) = &provider.api_key_env
            && !tools.bash_env_remove.iter().any(|n| n == name)
        {
            tools.bash_env_remove.push(name.clone());
        }
    }
    tools
}

/// The stores on disk.
pub struct Stores {
    /// Session index (`sessions.db`), forking through `transcripts`.
    pub sessions: Arc<SqliteSessionStore>,
    /// Transcripts.
    pub transcripts: Arc<JsonlTranscriptStore>,
    /// Memory files.
    pub memory: Arc<FsMemoryLoader>,
}

/// Opens the stores under `home` with `[store]` and `[context]` applied
/// (`store.sync_transcripts`, `context.max_import_depth`, `context.max_memory_bytes`).
///
/// # Errors
/// `Storage` when `sessions.db` cannot be opened.
pub async fn open_stores(home: &ManthanHome, config: &AgentConfig) -> Result<Stores, AgentError> {
    let transcripts =
        JsonlTranscriptStore::new(home.clone()).with_sync(config.store.sync_transcripts);
    let sessions = SqliteSessionStore::open(home)
        .await
        .map_err(|e| AgentError {
            code: AgentErrorCode::Storage,
            message: e.to_string(),
        })?
        .with_transcripts(transcripts.clone());
    let memory = FsMemoryLoader::new(home.clone(), config.context.max_import_depth)
        .with_max_bytes(usize::try_from(config.context.max_memory_bytes).unwrap_or(usize::MAX));
    Ok(Stores {
        sessions: Arc::new(sessions),
        transcripts: Arc::new(transcripts),
        memory: Arc::new(memory),
    })
}

/// The tools by name, with the specs the model sees (descriptions from `prompts/` where one
/// exists), in the order given.
#[derive(Clone)]
pub(crate) struct ToolCatalog {
    pub tools: Vec<Arc<dyn Tool>>,
    pub specs: Vec<ToolSpec>,
}

impl ToolCatalog {
    pub(crate) fn new(tools: Vec<Arc<dyn Tool>>) -> Self {
        let specs = tools
            .iter()
            .map(|tool| {
                let mut spec = tool.spec();
                if let Some(text) = prompts::tool_description(&spec.name) {
                    text.clone_into(&mut spec.description);
                }
                spec
            })
            .collect();
        Self { tools, specs }
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.tools.iter().find(|t| t.name() == name)
    }

    pub(crate) fn names(&self) -> String {
        self.tools
            .iter()
            .map(|t| t.name().to_owned())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_bash_is_closable_and_keys_are_removed() {
        let mut config = AgentConfig::default();
        let set = builtin_tools(&config);
        assert_eq!(set.resources.len(), 1);
        let names: Vec<_> = set.tools.iter().map(|t| t.name().to_owned()).collect();
        assert!(names.contains(&"bash".to_owned()) && names.contains(&"edit".to_owned()));
        let catalog = ToolCatalog::new(set.tools);
        let read = catalog.specs.iter().find(|s| s.name == "read").unwrap();
        assert_eq!(read.description, prompts::tool_description("read").unwrap());

        config.providers.insert(
            "x".to_owned(),
            serde_json::from_value(serde_json::json!({
                "kind": "anthropic",
                "base_url": "http://127.0.0.1:1/v1",
                "api_key_env": "MY_PROVIDER_KEY",
            }))
            .unwrap(),
        );
        let tools = effective_tools_config(&config);
        assert!(
            tools
                .bash_env_remove
                .contains(&"MY_PROVIDER_KEY".to_owned())
        );
        assert_eq!(effective_tools_config(&config), tools);
    }
}
