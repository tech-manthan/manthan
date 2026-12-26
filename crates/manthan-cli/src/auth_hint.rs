//! Authentication failures that say what to do next. [`with_auth_hint`] wraps a provider so
//! that every [`ProviderError::Auth`] it returns ends with the step that fixes it: `run
//! \`manthan login\`` for a Manthan Server login, the variable to check for an API key. The
//! TUI, `exec` (all three outputs), `/model` and `/doctor` then all say it the same way.

use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
use manthan_providers::chat::ChatRequest;
use manthan_providers::{
    ModelCapabilities, ModelInfo, ModelProvider, ProviderConfig, ProviderError, ProviderKind,
    ProviderStream, TokenCount,
};

/// What to do when provider `name` (configured as `config`) rejects its credentials.
pub fn hint_for(name: &str, config: &ProviderConfig) -> String {
    match (&config.api_key_env, config.kind) {
        (Some(var), _) => format!("check the API key in {var}"),
        (None, ProviderKind::ManthanServer) => "run `manthan login` to sign in again".to_owned(),
        (None, _) => {
            format!("the server wants an API key: set api_key_env in [providers.{name}]")
        }
    }
}

/// `error` with `hint` added when it is an authentication failure that does not already say
/// what to do (the stored login's own "run `manthan login` again").
pub fn add_hint(error: ProviderError, hint: &str) -> ProviderError {
    match error {
        ProviderError::Auth(message) if !message.contains("manthan login") => {
            let message = message.trim_end_matches(['.', ' ']);
            ProviderError::Auth(if message.is_empty() {
                hint.to_owned()
            } else {
                format!("{message}; {hint}")
            })
        }
        other => other,
    }
}

/// `provider`, with `hint` added to its authentication failures.
pub fn with_auth_hint(provider: Arc<dyn ModelProvider>, hint: String) -> Arc<dyn ModelProvider> {
    Arc::new(AuthHint {
        inner: provider,
        hint: Arc::from(hint),
    })
}

struct AuthHint {
    inner: Arc<dyn ModelProvider>,
    hint: Arc<str>,
}

#[async_trait]
impl ModelProvider for AuthHint {
    fn name(&self) -> &str {
        self.inner.name()
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        self.inner
            .list_models()
            .await
            .map_err(|e| add_hint(e, &self.hint))
    }

    async fn capabilities(&self, model: &str) -> Result<ModelCapabilities, ProviderError> {
        self.inner
            .capabilities(model)
            .await
            .map_err(|e| add_hint(e, &self.hint))
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        let stream = self
            .inner
            .stream_chat(request)
            .await
            .map_err(|e| add_hint(e, &self.hint))?;
        let hint = Arc::clone(&self.hint);
        Ok(stream
            .map(move |event| event.map_err(|e| add_hint(e, &hint)))
            .boxed())
    }

    async fn count_tokens(&self, request: &ChatRequest) -> Result<TokenCount, ProviderError> {
        self.inner
            .count_tokens(request)
            .await
            .map_err(|e| add_hint(e, &self.hint))
    }
}

#[cfg(test)]
mod tests {
    use manthan_providers::testing::ScriptedProvider;
    use manthan_providers::{ContentBlock, Message, Role};

    use super::*;

    fn config(kind: &str, api_key_env: Option<&str>) -> ProviderConfig {
        serde_json::from_value(serde_json::json!({
            "kind": kind,
            "base_url": "http://127.0.0.1:9/v1",
            "api_key_env": api_key_env,
        }))
        .unwrap()
    }

    fn request() -> ChatRequest {
        ChatRequest {
            model: "m".into(),
            system: Vec::new(),
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text { text: "hi".into() }],
            }],
            tools: Vec::new(),
            tool_choice: manthan_providers::ToolChoice::default(),
            max_output_tokens: None,
            temperature: None,
            reasoning: None,
            cache_points: Vec::new(),
        }
    }

    #[test]
    fn each_kind_of_login_gets_its_own_next_step() {
        assert_eq!(
            hint_for("manthan", &config("manthan-server", None)),
            "run `manthan login` to sign in again"
        );
        assert_eq!(
            hint_for("manthan", &config("manthan-server", Some("MANTHAN_KEY"))),
            "check the API key in MANTHAN_KEY"
        );
        assert_eq!(
            hint_for("oa", &config("openai", Some("OPENAI_API_KEY"))),
            "check the API key in OPENAI_API_KEY"
        );
        assert_eq!(
            hint_for("local", &config("openai-compatible", None)),
            "the server wants an API key: set api_key_env in [providers.local]"
        );
    }

    #[test]
    fn only_authentication_failures_get_the_hint_and_only_once() {
        let hint = "run `manthan login` to sign in again";
        assert_eq!(
            add_hint(ProviderError::Auth("invalid token.".into()), hint).to_string(),
            "authentication failed: invalid token; run `manthan login` to sign in again"
        );
        let expired = ProviderError::Auth("the login expired; run `manthan login` again".into());
        assert_eq!(add_hint(expired.clone(), hint), expired);
        let other = ProviderError::Unavailable("HTTP 503".into());
        assert_eq!(add_hint(other.clone(), hint), other);
    }

    /// Failures before and inside the stream both carry the hint.
    #[tokio::test]
    async fn the_wrapper_adds_the_hint_before_and_inside_a_stream() {
        let inner: Arc<dyn ModelProvider> = Arc::new(ScriptedProvider::new(
            "fake",
            [
                Err(ProviderError::Auth("bad key".into())),
                Ok(vec![Err(ProviderError::Auth("token revoked".into()))]),
            ],
        ));
        let provider = with_auth_hint(inner, "run `manthan login` to sign in again".into());
        assert_eq!(provider.name(), "fake");
        let Err(e) = provider.stream_chat(request()).await else {
            panic!("expected an error")
        };
        assert_eq!(
            e,
            ProviderError::Auth("bad key; run `manthan login` to sign in again".into())
        );
        let mut stream = provider.stream_chat(request()).await.unwrap();
        assert_eq!(
            stream.next().await,
            Some(Err(ProviderError::Auth(
                "token revoked; run `manthan login` to sign in again".into()
            )))
        );
    }
}
