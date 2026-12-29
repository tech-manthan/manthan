//! The `web_search` tool through Manthan Server (`[tools] web_search = true` with
//! `web_search_provider = "server"`): searches go to `POST <server>/v1/agent/web_search` with
//! the session's credentials, read for each search so a refreshed login is used: the API key of
//! the server's provider (`api_key_env`) when it has one, else the stored device login.

use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_core::AgentConfig;
use manthan_providers::{ProviderKind, TokenSource as _};
use manthan_store::ManthanHome;
use manthan_tools::Tool;
use manthan_tools::config::WebSearchProviderKind;
use manthan_tools::search_tool::WebSearchTool;
use manthan_tools::web_search::{
    SearchError, SearchQuery, SearchResult, ServerSearch, WebSearchProvider,
};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::config::server_of;
use crate::credentials::StoredLogin;

/// Where the key for a search comes from.
#[derive(Clone)]
enum Key {
    /// This environment variable.
    Env(String),
    /// The stored device login of the server.
    Login(Arc<StoredLogin>),
    /// None (the server answers 401, shown as unavailable).
    None,
}

/// [`ServerSearch`] with a key read per search.
pub struct LoginSearch {
    server: Url,
    key: Key,
    timeout: std::time::Duration,
}

#[async_trait]
impl WebSearchProvider for LoginSearch {
    fn name(&self) -> &'static str {
        "server"
    }

    async fn search(
        &self,
        query: &SearchQuery,
        cancel: &CancellationToken,
    ) -> Result<Vec<SearchResult>, SearchError> {
        let key = match &self.key {
            Key::Env(name) => std::env::var(name).map_err(|_| {
                SearchError::Unavailable(format!("{name} is not set (the server's API key)"))
            })?,
            Key::Login(login) => login
                .token()
                .await
                .map_err(|e| SearchError::Unavailable(e.to_string()))?
                .expose()
                .to_owned(),
            Key::None => String::new(),
        };
        let search = ServerSearch::new(self.server.as_str(), key, self.timeout)
            .ok_or_else(|| SearchError::Unavailable("the server URL is not http(s)".into()))?;
        search.search(query, cancel).await
    }
}

/// The tool, when it is switched on with the server as its provider; a problem (no server
/// URL) is added to `warnings` and leaves the tool out.
pub fn server_tool(
    home: &ManthanHome,
    config: &AgentConfig,
    warnings: &mut Vec<String>,
) -> Option<Arc<dyn Tool>> {
    let tools = &config.tools;
    if !tools.web_search || tools.web_search_provider != WebSearchProviderKind::Server {
        return None;
    }
    let Some(server) = config.server.url.clone() else {
        warnings.push(
            "web_search_provider = \"server\" needs [server] url (run `manthan login`); \
             web_search is off"
                .into(),
        );
        return None;
    };
    let key = key_for(home, config, &server);
    let endpoint = server
        .join(ServerSearch::PATH)
        .map_or_else(|_| server.to_string(), |u| u.to_string());
    let provider = LoginSearch {
        server,
        key,
        timeout: std::time::Duration::from_secs(tools.web_search_timeout_secs.max(1)),
    };
    Some(Arc::new(WebSearchTool::new(Arc::new(provider), endpoint)))
}

fn key_for(home: &ManthanHome, config: &AgentConfig, server: &Url) -> Key {
    let same = |u: &Url| u.origin() == server.origin();
    let env = config
        .providers
        .values()
        .filter(|pc| pc.kind == ProviderKind::ManthanServer)
        .filter(|pc| server_of(pc).is_some_and(|u| same(&u)))
        .find_map(|pc| pc.api_key_env.clone());
    if let Some(name) = env {
        return Key::Env(name);
    }
    match StoredLogin::load(home.root(), server) {
        Ok(Some(login)) => Key::Login(login),
        _ => Key::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> AgentConfig {
        let value: toml::Value = toml::from_str(text).unwrap();
        serde_json::from_value(serde_json::to_value(value).unwrap()).unwrap()
    }

    fn home() -> ManthanHome {
        ManthanHome::new(std::env::temp_dir().join(format!(
            "manthan-web-search-{}-{}",
            std::process::id(),
            crate::files::now_ms()
        )))
    }

    #[test]
    fn only_with_the_server_provider_and_a_server() {
        let mut warnings = Vec::new();
        let off = config("[tools]\nweb_search = true\n");
        assert!(server_tool(&home(), &off, &mut warnings).is_none());
        let no_server = config("[tools]\nweb_search = true\nweb_search_provider = \"server\"\n");
        assert!(server_tool(&home(), &no_server, &mut warnings).is_none());
        assert!(warnings[0].contains("[server] url"), "{warnings:?}");
        let on = config(
            "[server]\nurl = \"http://127.0.0.1:9\"\n[tools]\nweb_search = true\nweb_search_provider = \"server\"\n",
        );
        let tool = server_tool(&home(), &on, &mut warnings).unwrap();
        assert_eq!(tool.name(), "web_search");
    }

    #[tokio::test]
    async fn the_key_comes_from_the_providers_env_variable() {
        let on = config(
            "[server]\nurl = \"http://127.0.0.1:9\"\n[tools]\nweb_search = true\nweb_search_provider = \"server\"\n\
             [providers.manthan]\nkind = \"manthan-server\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"MANTHAN_TEST_NO_SUCH_KEY_VAR\"\n",
        );
        let server = on.server.url.clone().unwrap();
        let key = key_for(&home(), &on, &server);
        assert!(matches!(&key, Key::Env(n) if n == "MANTHAN_TEST_NO_SUCH_KEY_VAR"));
        let search = LoginSearch {
            server,
            key,
            timeout: std::time::Duration::from_secs(1),
        };
        let query = SearchQuery {
            q: "rust".into(),
            limit: 3,
            language: None,
            safe: 1,
        };
        let err = search
            .search(&query, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("is not set"), "{err}");
    }
}
