//! Fakes: a tool with a fixed kind, target and answer that records its calls.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manthan_agent_protocol::{ThreadId, ToolCallId};
use tokio_util::sync::CancellationToken;

use crate::{PermissionTarget, Tool, ToolContext, ToolError, ToolKind, ToolOutput, ToolsConfig};

/// A tool that answers every call with the same output.
pub struct FakeTool {
    name: String,
    description: String,
    kind: ToolKind,
    target: PermissionTarget,
    output: ToolOutput,
    calls: Mutex<Vec<serde_json::Value>>,
}

impl FakeTool {
    /// A tool `name` of `kind` that answers `content`. Its target is `PermissionTarget::None`.
    pub fn new(name: &str, kind: ToolKind, content: &str) -> Self {
        Self {
            name: name.to_owned(),
            description: format!("Fake tool {name} for tests."),
            kind,
            target: PermissionTarget::None,
            output: ToolOutput {
                content: content.to_owned(),
                is_error: false,
                truncation: None,
            },
            calls: Mutex::default(),
        }
    }

    /// Sets the permission target every call reports.
    #[must_use]
    pub fn with_target(mut self, target: PermissionTarget) -> Self {
        self.target = target;
        self
    }

    /// Inputs of every `run`, in order.
    pub fn calls(&self) -> Vec<serde_json::Value> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl Tool for FakeTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({ "type": "object" })
    }

    fn kind(&self) -> ToolKind {
        self.kind
    }

    fn permission_target(
        &self,
        _input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(self.target.clone())
    }

    async fn run(
        &self,
        input: serde_json::Value,
        _ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(input);
        Ok(self.output.clone())
    }
}

/// A context rooted at `root` with default config and a fresh cancellation token.
pub fn context(root: PathBuf) -> ToolContext {
    ToolContext {
        thread_id: ThreadId::new_v7(),
        call_id: ToolCallId("call_test".to_owned()),
        spill_dir: root.join(".spill"),
        cwd: root.clone(),
        project_root: root,
        cancel: CancellationToken::new(),
        progress: None,
        todos: Arc::default(),
        config: Arc::new(ToolsConfig::default()),
    }
}

/// A [`crate::web_search::WebSearchProvider`] that answers every query with the same results
/// and records the queries. No traffic.
#[derive(Default)]
pub struct FakeWebSearch {
    results: Vec<crate::web_search::SearchResult>,
    queries: Mutex<Vec<crate::web_search::SearchQuery>>,
}

impl FakeWebSearch {
    /// A provider that returns `results` (cut to the query's limit).
    pub fn new(results: Vec<crate::web_search::SearchResult>) -> Self {
        Self {
            results,
            queries: Mutex::default(),
        }
    }

    /// The queries received so far.
    pub fn queries(&self) -> Vec<crate::web_search::SearchQuery> {
        self.queries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl crate::web_search::WebSearchProvider for FakeWebSearch {
    fn name(&self) -> &'static str {
        "fake"
    }

    async fn search(
        &self,
        query: &crate::web_search::SearchQuery,
        cancel: &CancellationToken,
    ) -> Result<Vec<crate::web_search::SearchResult>, crate::web_search::SearchError> {
        crate::web_search::validate_query(query)?;
        if cancel.is_cancelled() {
            return Err(crate::web_search::SearchError::Cancelled);
        }
        self.queries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(query.clone());
        Ok(self
            .results
            .iter()
            .take(usize::from(query.limit))
            .cloned()
            .collect())
    }
}
