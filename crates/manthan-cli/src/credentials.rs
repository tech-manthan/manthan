//! `~/.manthan/credentials.json`: owner-only, one entry per server URL (the device login's
//! access and refresh token). Never printed, logged or placed in a transcript; `Debug` hides
//! the tokens.
//!
//! [`StoredLogin`] is the [`TokenSource`] the `manthan-server` provider uses: it refreshes the
//! access token shortly before it expires, and once after a 401.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use manthan_providers::{ProviderError, Secret, TokenSource};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::CliError;
use crate::files::{now_ms, read_json, write_json};
use crate::server::{ServerClient, TokenResponse, UserInfo};

/// Refresh this long before the access token expires.
const REFRESH_EARLY_MS: i64 = 30_000;

/// The file.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialsFile {
    /// Logins by server URL (without a trailing `/`).
    #[serde(default)]
    pub servers: BTreeMap<String, Login>,
}

impl std::fmt::Debug for CredentialsFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialsFile")
            .field("servers", &self.servers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// One login.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    /// Access token.
    pub access_token: String,
    /// Refresh token.
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// When the access token expires (Unix milliseconds; 0: unknown).
    #[serde(default)]
    pub expires_at: i64,
    /// Who logged in.
    #[serde(default)]
    pub user: UserInfo,
    /// When the login happened (Unix milliseconds).
    #[serde(default)]
    pub logged_in_at: i64,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("expires_at", &self.expires_at)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl Login {
    /// A login from a token response.
    pub fn from_response(token: &TokenResponse, previous_user: Option<&UserInfo>) -> Self {
        let now = now_ms();
        let expires_in = i64::try_from(token.expires_in).unwrap_or(0);
        Self {
            access_token: token.access_token.clone(),
            refresh_token: token.refresh_token.clone(),
            expires_at: if expires_in > 0 {
                now + expires_in * 1000
            } else {
                0
            },
            user: token
                .user
                .clone()
                .or_else(|| previous_user.cloned())
                .unwrap_or_default(),
            logged_in_at: now,
        }
    }

    fn fresh(&self, now: i64) -> bool {
        self.expires_at == 0 || now + REFRESH_EARLY_MS < self.expires_at
    }
}

/// The key of a server in the file: its URL without a trailing `/`.
pub fn server_key(url: &Url) -> String {
    url.as_str().trim_end_matches('/').to_owned()
}

/// The credentials file under `home`.
pub fn path(home: &Path) -> PathBuf {
    home.join("credentials.json")
}

/// Reads the file (missing: empty).
pub fn read(home: &Path) -> Result<CredentialsFile, CliError> {
    read_json(&path(home))
}

/// The login for `server`, if any.
pub fn get(home: &Path, server: &Url) -> Result<Option<Login>, CliError> {
    Ok(read(home)?.servers.remove(&server_key(server)))
}

/// Stores (or replaces) the login for `server`.
pub fn put(home: &Path, server: &Url, login: Login) -> Result<(), CliError> {
    let mut file = read(home)?;
    file.servers.insert(server_key(server), login);
    write_json(&path(home), &file)
}

/// Removes the login for `server`; returns it.
pub fn remove(home: &Path, server: &Url) -> Result<Option<Login>, CliError> {
    let mut file = read(home)?;
    let old = file.servers.remove(&server_key(server));
    if old.is_some() {
        write_json(&path(home), &file)?;
    }
    Ok(old)
}

/// The stored device login of one server, as a [`TokenSource`].
pub struct StoredLogin {
    home: PathBuf,
    client: ServerClient,
    state: tokio::sync::Mutex<Login>,
}

impl StoredLogin {
    /// The login for `server` from the file, or `None` when not logged in.
    pub fn load(home: &Path, server: &Url) -> Result<Option<Arc<Self>>, CliError> {
        let Some(login) = get(home, server)? else {
            return Ok(None);
        };
        Ok(Some(Arc::new(Self {
            home: home.to_path_buf(),
            client: ServerClient::new(server.clone())?,
            state: tokio::sync::Mutex::new(login),
        })))
    }

    async fn refresh_locked(&self, login: &mut Login) -> Result<(), ProviderError> {
        let relogin = || ProviderError::Auth("the login expired; run `manthan login` again".into());
        let Some(refresh) = login.refresh_token.clone() else {
            return Err(relogin());
        };
        let answer = self
            .client
            .refresh(&refresh)
            .await
            .map_err(|e| ProviderError::Unavailable(e.to_string()))?;
        let Some(token) = answer else {
            return Err(relogin());
        };
        let mut next = Login::from_response(&token, Some(&login.user));
        next.logged_in_at = login.logged_in_at;
        if next.refresh_token.is_none() {
            next.refresh_token = Some(refresh);
        }
        put(&self.home, self.client.base(), next.clone())
            .map_err(|e| ProviderError::Config(e.to_string()))?;
        *login = next;
        Ok(())
    }
}

#[async_trait]
impl TokenSource for StoredLogin {
    async fn token(&self) -> Result<Secret, ProviderError> {
        let mut login = self.state.lock().await;
        if !login.fresh(now_ms()) {
            self.refresh_locked(&mut login).await?;
        }
        Ok(Secret::new(login.access_token.clone()))
    }

    async fn refresh(&self) -> Result<Secret, ProviderError> {
        let mut login = self.state.lock().await;
        self.refresh_locked(&mut login).await?;
        Ok(Secret::new(login.access_token.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_tokens_and_file_round_trips() {
        let home = std::env::temp_dir().join(format!("manthan-cli-creds-{}", now_ms()));
        let url = Url::parse("http://127.0.0.1:9/").unwrap();
        let login = Login {
            access_token: "secret-access".into(),
            refresh_token: Some("secret-refresh".into()),
            expires_at: 5,
            user: UserInfo {
                email: "a@example.org".into(),
                ..UserInfo::default()
            },
            logged_in_at: 1,
        };
        assert!(!format!("{login:?}").contains("secret"));
        put(&home, &url, login.clone()).unwrap();
        let file = read(&home).unwrap();
        assert!(!format!("{file:?}").contains("secret"));
        assert_eq!(file.servers["http://127.0.0.1:9"], login);
        assert_eq!(get(&home, &url).unwrap(), Some(login.clone()));
        assert_eq!(remove(&home, &url).unwrap(), Some(login));
        assert_eq!(get(&home, &url).unwrap(), None);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn freshness_uses_a_margin() {
        let mut login = Login {
            access_token: String::new(),
            refresh_token: None,
            expires_at: 0,
            user: UserInfo::default(),
            logged_in_at: 0,
        };
        assert!(login.fresh(1_000));
        login.expires_at = 100_000;
        assert!(login.fresh(1_000));
        assert!(!login.fresh(80_000));
    }
}
