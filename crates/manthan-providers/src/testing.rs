//! Fakes: a provider that replays scripted responses and records requests.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;

use crate::{
    ChatRequest, ModelCapabilities, ModelInfo, ModelProvider, PromptCache, ProviderError,
    ProviderEvent, ProviderStream, TokenCount,
};

/// One scripted response: the events of one `stream_chat` call, or an error before streaming.
pub type ScriptedResponse = Result<Vec<Result<ProviderEvent, ProviderError>>, ProviderError>;

/// Replays responses in order; fails with `Unavailable` when the script runs out. Token counts
/// are `chars / 4` of the request JSON (an estimate, `exact: false`).
pub struct ScriptedProvider {
    name: String,
    capabilities: ModelCapabilities,
    script: Mutex<VecDeque<ScriptedResponse>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl ScriptedProvider {
    /// A provider called `name` with these responses.
    pub fn new(name: &str, script: impl IntoIterator<Item = ScriptedResponse>) -> Self {
        Self {
            name: name.to_owned(),
            capabilities: Self::default_capabilities(),
            script: Mutex::new(script.into_iter().collect()),
            requests: Mutex::default(),
        }
    }

    /// Capabilities every model of the fake reports unless replaced.
    pub fn default_capabilities() -> ModelCapabilities {
        ModelCapabilities {
            context_window: 32_768,
            max_output_tokens: 4_096,
            vision: false,
            tool_calling: true,
            parallel_tool_calls: true,
            reasoning: false,
            prompt_cache: PromptCache::AutomaticPrefix,
        }
    }

    /// Replaces the capabilities.
    #[must_use]
    pub fn with_capabilities(mut self, capabilities: ModelCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Appends a response to the script.
    pub fn push(&self, response: ScriptedResponse) {
        self.script
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(response);
    }

    /// Every request `stream_chat` received, in order.
    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl ModelProvider for ScriptedProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(vec![ModelInfo {
            id: "fake-model".to_owned(),
            capabilities: Some(self.capabilities.clone()),
        }])
    }

    async fn capabilities(&self, _model: &str) -> Result<ModelCapabilities, ProviderError> {
        Ok(self.capabilities.clone())
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        let next = self
            .script
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or_else(|| Err(ProviderError::Unavailable("script exhausted".to_owned())))?;
        Ok(Box::pin(futures::stream::iter(next)))
    }

    async fn count_tokens(&self, request: &ChatRequest) -> Result<TokenCount, ProviderError> {
        let chars = serde_json::to_string(request).map_or(0, |s| s.chars().count());
        Ok(TokenCount {
            tokens: (chars / 4) as u64,
            exact: false,
        })
    }
}
