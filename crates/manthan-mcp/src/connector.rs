//! The real [`McpConnector`]: stdio servers started by us (in the sandbox when one is set),
//! streamable HTTP through rmcp over reqwest with stored OAuth tokens, and legacy SSE.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;

use crate::client::{ClientOptions, Offers, RmcpClient};
use crate::oauth::CredentialStore;
use crate::stdio::{ProcessSpec, ProcessWrapper};
use crate::{
    ClientHandlers, McpClient, McpConfig, McpConnector, McpError, McpServerConfig, ScopedServer,
};

/// Looks up environment variables for `${VAR}`.
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Connects servers for real.
pub struct RmcpConnector {
    config: McpConfig,
    cwd: PathBuf,
    wrapper: Option<Arc<dyn ProcessWrapper>>,
    credentials: Option<CredentialStore>,
    env: EnvLookup,
    http: reqwest::Client,
}

impl std::fmt::Debug for RmcpConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RmcpConnector")
            .field("config", &self.config)
            .field("cwd", &self.cwd)
            .field("sandboxed", &self.wrapper.is_some())
            .finish_non_exhaustive()
    }
}

impl RmcpConnector {
    /// Stdio servers start in `cwd` unless their config names another folder.
    #[must_use]
    pub fn new(config: McpConfig, cwd: PathBuf) -> Self {
        Self {
            config,
            cwd,
            wrapper: None,
            credentials: None,
            env: Arc::new(crate::expand::env_lookup),
            http: reqwest::Client::new(),
        }
    }

    /// Stdio servers start through `wrapper` (the OS sandbox).
    #[must_use]
    pub fn with_wrapper(mut self, wrapper: Arc<dyn ProcessWrapper>) -> Self {
        self.wrapper = Some(wrapper);
        self
    }

    /// OAuth tokens come from `store`.
    #[must_use]
    pub fn with_credentials(mut self, store: CredentialStore) -> Self {
        self.credentials = Some(store);
        self
    }

    /// `${VAR}` comes from `env` instead of the process environment.
    #[must_use]
    pub fn with_env(mut self, env: EnvLookup) -> Self {
        self.env = env;
        self
    }

    /// The HTTP client used for HTTP and SSE servers and for OAuth.
    #[must_use]
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    fn options(&self, server: &str, handlers: Arc<dyn ClientHandlers>) -> ClientOptions {
        ClientOptions {
            server: server.to_owned(),
            handlers,
            offers: Offers {
                sampling: self.config.sampling,
                elicitation: self.config.elicitation,
            },
            startup_timeout: Duration::from_secs(self.config.startup_timeout_secs.max(1)),
            request_timeout: Duration::from_secs(self.config.tool_timeout_secs.max(1)),
        }
    }

    /// The stored token of `url`, refreshed first when it expired. Errors reading the store
    /// are logged and treated as no token.
    async fn token(&self, url: &str) -> Option<String> {
        let store = self.credentials.as_ref()?;
        let token = match store.get(url) {
            Ok(t) => t?,
            Err(e) => {
                tracing::warn!("{e}");
                return None;
            }
        };
        if token.expired() {
            return crate::oauth::refresh(&self.http, store, url)
                .await
                .ok()
                .flatten()
                .map(|t| t.access_token);
        }
        Some(token.access_token)
    }

    async fn connect_http(
        &self,
        name: &str,
        url: &str,
        headers: &BTreeMap<String, String>,
        handlers: Arc<dyn ClientHandlers>,
    ) -> Result<RmcpClient, McpError> {
        let static_auth = headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case("authorization"));
        let mut custom = HashMap::new();
        for (k, v) in headers {
            let key = http::HeaderName::from_bytes(k.as_bytes())
                .map_err(|e| McpError::Config(format!("server {name}: header {k}: {e}")))?;
            let value = http::HeaderValue::from_str(v)
                .map_err(|e| McpError::Config(format!("server {name}: header {k}: {e}")))?;
            custom.insert(key, value);
        }
        let attempt = |token: Option<String>| {
            let mut config = StreamableHttpClientTransportConfig::with_uri(url.to_owned())
                .custom_headers(custom.clone());
            if let Some(t) = token {
                config = config.auth_header(t);
            }
            StreamableHttpClientTransport::with_client(self.http.clone(), config)
        };
        let token = if static_auth {
            None
        } else {
            self.token(url).await
        };
        let had_token = token.is_some();
        match RmcpClient::start(
            self.options(name, Arc::clone(&handlers)),
            attempt(token),
            None,
            Vec::new(),
        )
        .await
        {
            Ok(c) => Ok(c),
            // A stored token was refused: refresh once and try again.
            Err((McpError::NeedsAuth(_), _)) if had_token => {
                let refreshed = match &self.credentials {
                    Some(store) => crate::oauth::refresh(&self.http, store, url)
                        .await
                        .ok()
                        .flatten(),
                    None => None,
                };
                let Some(t) = refreshed else {
                    return Err(McpError::NeedsAuth(name.to_owned()));
                };
                RmcpClient::start(
                    self.options(name, handlers),
                    attempt(Some(t.access_token)),
                    None,
                    Vec::new(),
                )
                .await
                .map_err(|(e, _)| e)
            }
            Err((e, _)) => Err(e),
        }
    }
}

#[async_trait]
impl McpConnector for RmcpConnector {
    async fn connect(
        &self,
        server: &ScopedServer,
        handlers: Arc<dyn ClientHandlers>,
    ) -> Result<Arc<dyn McpClient>, McpError> {
        let env = Arc::clone(&self.env);
        let config = server.resolve(&move |n| env(n))?;
        let client = match config {
            McpServerConfig::Stdio {
                command,
                args,
                env,
                cwd,
            } => {
                let cwd = match cwd {
                    Some(c) if c.is_absolute() => c,
                    Some(c) => self.cwd.join(c),
                    None => self.cwd.clone(),
                };
                let spec = ProcessSpec {
                    program: command,
                    args,
                    cwd,
                    env,
                    clear_env: false,
                };
                let (process, stdout, stdin) =
                    crate::stdio::start(&server.name, spec, self.wrapper.as_deref())?;
                RmcpClient::start(
                    self.options(&server.name, handlers),
                    (stdout, stdin),
                    Some(process),
                    Vec::new(),
                )
                .await
                .map_err(|(e, _)| e)?
            }
            McpServerConfig::Http { url, headers, .. } => {
                self.connect_http(&server.name, &url, &headers, handlers)
                    .await?
            }
            McpServerConfig::Sse { url, headers } => {
                let static_auth = headers
                    .keys()
                    .any(|k| k.eq_ignore_ascii_case("authorization"));
                let token = if static_auth {
                    None
                } else {
                    self.token(&url).await
                };
                let (stream, tasks) =
                    crate::sse::connect(&server.name, &self.http, &url, &headers, token.as_deref())
                        .await?;
                RmcpClient::start(self.options(&server.name, handlers), stream, None, tasks)
                    .await
                    .map_err(|(e, _)| e)?
            }
        };
        Ok(Arc::new(client))
    }
}
