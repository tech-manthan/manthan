//! Capabilities: provider-reported values, config overrides, a per-model cache, and the token
//! estimate used where no tokenizer endpoint exists.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use crate::config::ModelOverrides;
use crate::{
    ChatRequest, ContentBlock, ModelCapabilities, PromptCache, ProviderConfig, ProviderError,
    TokenCount,
};

/// What a provider reported for one model; `None` fields are unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Reported {
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub vision: Option<bool>,
    pub tool_calling: Option<bool>,
    pub parallel_tool_calls: Option<bool>,
    pub reasoning: Option<bool>,
}

/// Applies `[providers.<name>.models."<id>"]` over `reported`. Without a context window from
/// either, the model cannot be used (the agent needs it for the token meter and compaction).
pub(crate) fn resolve(
    provider: &str,
    model: &str,
    config: &ProviderConfig,
    reported: &Reported,
    prompt_cache: PromptCache,
) -> Result<ModelCapabilities, ProviderError> {
    let overrides = config.models.get(model).cloned().unwrap_or_default();
    let ModelOverrides {
        context_window,
        max_output_tokens,
        vision,
        tool_calling,
    } = overrides;
    let context_window = context_window.or(reported.context_window).ok_or_else(|| {
        ProviderError::Config(format!(
            "the context window of {model} is unknown: set \
             [providers.{provider}.models.\"{model}\"] context_window"
        ))
    })?;
    let tool_calling = tool_calling.or(reported.tool_calling).unwrap_or(true);
    Ok(ModelCapabilities {
        context_window,
        max_output_tokens: max_output_tokens
            .or(reported.max_output_tokens)
            .unwrap_or(context_window)
            .min(context_window),
        vision: vision.or(reported.vision).unwrap_or(false),
        tool_calling,
        parallel_tool_calls: tool_calling && reported.parallel_tool_calls.unwrap_or(true),
        reasoning: reported.reasoning.unwrap_or(false),
        prompt_cache,
    })
}

/// Capabilities already resolved, per model id.
#[derive(Default)]
pub(crate) struct CapsCache(Mutex<HashMap<String, ModelCapabilities>>);

impl CapsCache {
    pub(crate) fn get(&self, model: &str) -> Option<ModelCapabilities> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(model)
            .cloned()
    }

    pub(crate) fn put(&self, model: &str, caps: &ModelCapabilities) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(model.to_owned(), caps.clone());
    }
}

/// Tokens counted for one image in an estimate (a 1568-pixel image is about 1600 tokens on
/// the providers that publish a formula).
pub const IMAGE_TOKENS: usize = 1600;

/// An estimate of the prompt tokens: about four characters per token over the text the model
/// reads (system, tool schemas, message content), plus a few tokens per message for the chat
/// template. `exact: false`.
pub(crate) fn estimate(request: &ChatRequest) -> TokenCount {
    let mut chars = 0usize;
    let mut items = 0usize;
    for system in &request.system {
        chars += system.chars().count();
        items += 1;
    }
    for tool in &request.tools {
        chars += tool.name.len() + tool.description.chars().count();
        chars += tool.input_schema.to_string().chars().count();
        items += 1;
    }
    for message in &request.messages {
        items += 1;
        for block in &message.content {
            chars += match block {
                ContentBlock::Text { text } | ContentBlock::Reasoning { text, .. } => {
                    text.chars().count()
                }
                ContentBlock::ToolUse { name, input, .. } => {
                    name.len() + input.to_string().chars().count()
                }
                ContentBlock::ToolResult { content, .. } => content.chars().count(),
                // About 1600 tokens for an image at the usual size limit, not its base64.
                ContentBlock::Image { .. } => IMAGE_TOKENS * 4,
            };
        }
    }
    let tokens = chars.div_ceil(4) + items * 4;
    TokenCount {
        tokens: u64::try_from(tokens).unwrap_or(u64::MAX),
        exact: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(models: &serde_json::Value) -> ProviderConfig {
        serde_json::from_value(serde_json::json!({
            "kind": "openai-compatible",
            "base_url": "http://127.0.0.1:1/v1",
            "models": models,
        }))
        .unwrap()
    }

    #[test]
    fn overrides_win_and_unknown_window_is_a_config_error() {
        let reported = Reported {
            context_window: Some(8192),
            max_output_tokens: Some(4096),
            vision: Some(true),
            tool_calling: Some(true),
            ..Reported::default()
        };
        let cfg =
            config(&serde_json::json!({"m": {"context_window": 4096, "tool_calling": false}}));
        let caps = resolve("p", "m", &cfg, &reported, PromptCache::AutomaticPrefix).unwrap();
        assert_eq!(caps.context_window, 4096);
        assert_eq!(caps.max_output_tokens, 4096);
        assert!(caps.vision);
        assert!(!caps.tool_calling && !caps.parallel_tool_calls);

        let err = resolve("p", "other", &cfg, &Reported::default(), PromptCache::None).unwrap_err();
        assert!(
            matches!(&err, ProviderError::Config(m) if m.contains("[providers.p.models.\"other\"]")),
            "{err}"
        );
    }

    #[test]
    fn estimate_counts_every_part() {
        let request: ChatRequest = serde_json::from_value(serde_json::json!({
            "model": "m",
            "system": ["x".repeat(400)],
            "messages": [{"role": "user", "content": [{"type": "text", "text": "y".repeat(40)}]}],
            "tools": [],
            "tool_choice": {"type": "auto"},
            "max_output_tokens": null,
            "temperature": null,
            "reasoning": null,
            "cache_points": [],
        }))
        .unwrap();
        assert_eq!(
            estimate(&request),
            TokenCount {
                tokens: 100 + 10 + 8,
                exact: false
            }
        );
    }
}
