//! Credentials a provider sends: an API key, or a refreshable bearer token (Manthan Server device
//! login). Secrets never appear in `Debug` output, error messages or logs.

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;

use crate::{ProviderConfig, ProviderError};

/// A secret string. `Debug` and `Display` print `***`; read it with [`Secret::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a secret.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The secret itself. Only the HTTP layer calls this, to set a header.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// Supplies a bearer token that can expire, such as the access token of `manthan login`. The
/// CLI (2.F) implements it over `~/.manthan/credentials.json` and the server's refresh endpoint.
#[async_trait]
pub trait TokenSource: Send + Sync + 'static {
    /// The current access token.
    async fn token(&self) -> Result<Secret, ProviderError>;

    /// Called once after the provider answered 401 to [`TokenSource::token`]'s value: get a new
    /// token (refresh flow). An error here ends the call with that error (usually
    /// [`ProviderError::Auth`] saying to run `manthan login` again).
    async fn refresh(&self) -> Result<Secret, ProviderError>;
}

/// What a provider authenticates with.
#[derive(Clone, Default)]
pub enum Credentials {
    /// Nothing (a local OpenAI-compatible server without auth).
    #[default]
    None,
    /// A fixed API key (Anthropic, OpenAI, an OpenAI-compatible endpoint, or a Manthan Server
    /// API key).
    ApiKey(Secret),
    /// A refreshable bearer token (Manthan Server device login).
    Token(Arc<dyn TokenSource>),
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::None => "Credentials::None",
            Self::ApiKey(_) => "Credentials::ApiKey(***)",
            Self::Token(_) => "Credentials::Token(***)",
        })
    }
}

impl Credentials {
    /// The API key from the environment variable named by `config.api_key_env`, or
    /// [`Credentials::None`] when no variable is named.
    ///
    /// # Errors
    /// [`ProviderError::Config`] if the variable is named but unset or empty (the message names
    /// the variable, never a value).
    pub fn from_env(config: &ProviderConfig) -> Result<Self, ProviderError> {
        Self::from_lookup(config, |name| std::env::var(name).ok())
    }

    /// As [`Credentials::from_env`], reading variables through `lookup` (for tests).
    ///
    /// # Errors
    /// As [`Credentials::from_env`].
    pub fn from_lookup(
        config: &ProviderConfig,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ProviderError> {
        let Some(name) = config.api_key_env.as_deref() else {
            return Ok(Self::None);
        };
        match lookup(name) {
            Some(value) if !value.trim().is_empty() => Ok(Self::ApiKey(Secret::new(value.trim()))),
            _ => Err(ProviderError::Config(format!(
                "environment variable {name} (api_key_env) is not set"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(env: Option<&str>) -> ProviderConfig {
        serde_json::from_value(serde_json::json!({
            "kind": "anthropic",
            "base_url": "http://127.0.0.1:1/v1",
            "api_key_env": env,
        }))
        .unwrap()
    }

    #[test]
    fn key_comes_from_the_named_variable() {
        let lookup = |name: &str| (name == "MY_KEY").then(|| " sk-test \n".to_owned());
        let creds = Credentials::from_lookup(&config(Some("MY_KEY")), lookup).unwrap();
        let Credentials::ApiKey(key) = &creds else {
            panic!("{creds:?}")
        };
        assert_eq!(key.expose(), "sk-test");
        assert_eq!(format!("{creds:?}"), "Credentials::ApiKey(***)");
        assert_eq!(format!("{key:?} {key}"), "Secret(***) ***");
    }

    #[test]
    fn missing_variable_is_a_config_error_naming_it() {
        let err = Credentials::from_lookup(&config(Some("MY_KEY")), |_| None).unwrap_err();
        assert_eq!(
            err,
            ProviderError::Config("environment variable MY_KEY (api_key_env) is not set".into())
        );
        let empty = Credentials::from_lookup(&config(Some("MY_KEY")), |_| Some("  ".into()));
        assert!(empty.is_err());
        let none = Credentials::from_lookup(&config(None), |_| Some("x".into())).unwrap();
        assert!(matches!(none, Credentials::None));
    }
}
