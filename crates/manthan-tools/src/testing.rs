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
                images: Vec::new(),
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
        sandbox: None,
        media: None,
        questions: None,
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

/// A [`crate::code_runner::CodeRunner`] that runs nothing: it records each request and answers
/// with the output set by [`FakeCodeRunner::answer`] (an empty success by default). An optional
/// delay keeps runs busy, for concurrency tests.
#[derive(Default)]
pub struct FakeCodeRunner {
    answer: Mutex<Option<Result<crate::code_runner::RunOutput, crate::code_runner::RunError>>>,
    requests: Mutex<Vec<crate::code_runner::RunRequest>>,
    delay: Mutex<std::time::Duration>,
}

impl FakeCodeRunner {
    /// The next runs answer `answer`.
    pub fn answer(
        &self,
        answer: Result<crate::code_runner::RunOutput, crate::code_runner::RunError>,
    ) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
    }

    /// Each run takes this long (or until cancelled).
    pub fn delay(&self, delay: std::time::Duration) {
        *self.delay.lock().unwrap_or_else(PoisonError::into_inner) = delay;
    }

    /// The requests received so far.
    pub fn requests(&self) -> Vec<crate::code_runner::RunRequest> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl crate::code_runner::CodeRunner for FakeCodeRunner {
    fn name(&self) -> &'static str {
        "fake"
    }

    async fn run(
        &self,
        request: &crate::code_runner::RunRequest,
        cancel: &CancellationToken,
    ) -> Result<crate::code_runner::RunOutput, crate::code_runner::RunError> {
        crate::code_runner::validate(request, &crate::code_runner::SandboxSettings::default())?;
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.clone());
        let delay = *self.delay.lock().unwrap_or_else(PoisonError::into_inner);
        if !delay.is_zero() {
            tokio::select! {
                () = cancel.cancelled() => return Err(crate::code_runner::RunError::Cancelled),
                () = tokio::time::sleep(delay) => {}
            }
        }
        self.answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| {
                Ok(crate::code_runner::RunOutput {
                    exit_code: Some(0),
                    ..crate::code_runner::RunOutput::default()
                })
            })
    }
}
