//! OAuth 2.1 against the local fake authorization server: discovery, dynamic registration,
//! PKCE with the loopback redirect, the private token file, refresh on 401 and on expiry,
//! and the needs-auth state. No real service is contacted.
#![allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::InputResponse;
use manthan_mcp::oauth::{self, CredentialStore};
use manthan_mcp::testing::http::FakeHttpServer;
use manthan_mcp::{
    ClientHandlers, McpConfig, McpConnector, McpError, McpNotification, McpScope, McpServerConfig,
    OAuthSettings, RmcpConnector, SamplingRequest, ScopedServer,
};
use tokio_util::sync::CancellationToken;

struct Nobody;
#[async_trait]
impl ClientHandlers for Nobody {
    async fn elicit(&self, _: &str, _: String, _: serde_json::Value) -> InputResponse {
        InputResponse::Cancel
    }
    async fn sample(&self, _: SamplingRequest) -> Result<String, String> {
        Err("no".into())
    }
    fn roots(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn notify(&self, _: &str, _: McpNotification) {}
}

fn server(url: &str) -> ScopedServer {
    ScopedServer {
        name: "secure".into(),
        scope: McpScope::User,
        config: McpServerConfig::Http {
            url: url.into(),
            headers: BTreeMap::new(),
            oauth: None,
        },
    }
}

/// Signs in the way a person would: the "browser" follows the authorize page's redirect to
/// the loopback listener while `finish` waits for it.
async fn sign_in(
    url: &str,
    store: &CredentialStore,
    settings: Option<&OAuthSettings>,
) -> oauth::StoredToken {
    let http = reqwest::Client::new();
    let challenge = oauth::probe(&http, url)
        .await
        .unwrap()
        .expect("the server asks for auth");
    assert!(challenge.resource_metadata.is_some());
    let pending = oauth::begin_sign_in(&http, url, &challenge, settings)
        .await
        .unwrap();
    let authorize = pending.authorize_url().to_owned();
    assert!(
        authorize.contains("code_challenge_method=S256") && authorize.contains("scope=read"),
        "{authorize}"
    );
    let browser = tokio::spawn(async move {
        let page = reqwest::get(&authorize).await.unwrap();
        assert!(page.status().is_success());
        page.text().await.unwrap()
    });
    let token = pending
        .finish(store, Duration::from_secs(10))
        .await
        .unwrap();
    assert!(browser.await.unwrap().contains("Signed in"));
    token
}

#[tokio::test]
async fn sign_in_then_connect_then_refresh() {
    let fake = FakeHttpServer::start(true).await.unwrap();
    let url = format!("{}/mcp", fake.base());
    let dir = tempfile::tempdir().unwrap();
    let store = CredentialStore::in_home(dir.path());
    let handlers: Arc<dyn ClientHandlers> = Arc::new(Nobody);
    let connector = RmcpConnector::new(
        McpConfig {
            enabled: true,
            ..McpConfig::default()
        },
        dir.path().into(),
    )
    .with_credentials(store.clone());

    // No token yet: the server needs the user to sign in.
    let e = connector
        .connect(&server(&url), handlers.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(e, McpError::NeedsAuth("secure".into()));

    let token = sign_in(&url, &store, None).await;
    assert_eq!(fake.with(|s| s.registrations), 1);
    assert_eq!(store.get(&url).unwrap().unwrap(), token);
    assert_eq!(token.client_id, "client-1");

    let client = connector
        .connect(&server(&url), handlers.clone())
        .await
        .unwrap();
    let r = client
        .call_tool(
            "echo",
            serde_json::json!({"text": "x"}),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!r.is_error);
    client.close().await;
    assert!(fake.with(|s| {
        s.seen_auth
            .contains(&format!("Bearer {}", token.access_token))
    }));

    // The server forgets the access token: one refresh, then it works again.
    fake.with(|s| s.access.clear());
    let client = connector
        .connect(&server(&url), handlers.clone())
        .await
        .unwrap();
    client.close().await;
    let refreshed = store.get(&url).unwrap().unwrap();
    assert_ne!(refreshed.access_token, token.access_token);
    assert_ne!(refreshed.refresh_token, token.refresh_token);

    // An expired token is refreshed before connecting.
    fake.with(|s| s.expires_in = Some(0));
    let expired = oauth::refresh(&reqwest::Client::new(), &store, &url)
        .await
        .unwrap()
        .unwrap();
    assert!(expired.expired());
    fake.with(|s| s.expires_in = None);
    let client = connector
        .connect(&server(&url), handlers.clone())
        .await
        .unwrap();
    client.close().await;
    assert!(!store.get(&url).unwrap().unwrap().expired());

    // Both tokens refused: the stored token is dropped and the server needs sign-in again.
    fake.with(|s| {
        s.access.clear();
        s.refresh.clear();
    });
    let e = connector
        .connect(&server(&url), handlers)
        .await
        .err()
        .unwrap();
    assert_eq!(e, McpError::NeedsAuth("secure".into()));
    assert!(store.get(&url).unwrap().is_none());
}

#[tokio::test]
async fn a_configured_client_id_skips_registration_and_the_redirect_checks_state() {
    let fake = FakeHttpServer::start(true).await.unwrap();
    let url = format!("{}/mcp", fake.base());
    let dir = tempfile::tempdir().unwrap();
    let store = CredentialStore::in_home(dir.path());
    let settings = OAuthSettings {
        client_id: "preset".into(),
        scopes: vec!["read".into(), "extra".into()],
    };
    let http = reqwest::Client::new();
    let challenge = oauth::probe(&http, &url).await.unwrap().unwrap();
    let pending = oauth::begin_sign_in(&http, &url, &challenge, Some(&settings))
        .await
        .unwrap();
    assert!(pending.authorize_url().contains("client_id=preset"));
    assert!(pending.authorize_url().contains("scope=read+extra"));
    assert_eq!(fake.with(|s| s.registrations), 0);

    // A forged redirect (wrong state) is refused and the sign-in keeps waiting.
    let redirect = url::Url::parse(pending.authorize_url()).unwrap();
    let loopback = redirect
        .query_pairs()
        .find(|(k, _)| k == "redirect_uri")
        .unwrap()
        .1
        .into_owned();
    let authorize = pending.authorize_url().to_owned();
    let browser = tokio::spawn(async move {
        let forged = reqwest::get(format!("{loopback}?code=stolen&state=wrong"))
            .await
            .unwrap();
        assert_eq!(forged.status(), reqwest::StatusCode::BAD_REQUEST);
        let other = reqwest::get(format!(
            "{}/favicon.ico",
            loopback.trim_end_matches("/callback")
        ))
        .await
        .unwrap();
        assert_eq!(other.status(), reqwest::StatusCode::NOT_FOUND);
        reqwest::get(&authorize).await.unwrap().status()
    });
    let token = pending
        .finish(&store, Duration::from_secs(10))
        .await
        .unwrap();
    assert!(browser.await.unwrap().is_success());
    assert_eq!(token.client_id, "preset");

    // Without a browser the sign-in gives up after its timeout.
    let pending = oauth::begin_sign_in(&http, &url, &challenge, Some(&settings))
        .await
        .unwrap();
    let e = pending
        .finish(&store, Duration::from_millis(100))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("in time"), "{e}");

    // A server that does not ask for auth has no challenge; a closed port is an error.
    let open = FakeHttpServer::start(false).await.unwrap();
    assert!(
        oauth::probe(&http, &format!("{}/mcp", open.base()))
            .await
            .unwrap()
            .is_none()
    );
    assert!(oauth::probe(&http, "http://127.0.0.1:9/mcp").await.is_err());
    // No metadata anywhere: discovery fails with a reason.
    let e = oauth::discover(
        &http,
        "http://127.0.0.1:9/mcp",
        &oauth::Challenge::default(),
    )
    .await
    .unwrap_err();
    assert!(
        e.to_string().contains("no authorization server metadata"),
        "{e}"
    );
}
