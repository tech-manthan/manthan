//! `manthan login` (device flow against Manthan Server), `manthan logout`, `manthan status`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use manthan_agent_core::AgentConfig;
use url::Url;

use crate::config::{LoginUpdate, apply_login, model_label};
use crate::credentials::{self, Login};
use crate::files::now_ms;
use crate::flags::{self, FlagsCache};
use crate::server::{Poll, ServerClient};
use crate::{CliError, trust};

/// What `manthan login` needs.
#[derive(Debug, Clone)]
pub struct LoginOptions {
    /// The server's `public_url`.
    pub server: Url,
    /// `client_id` for the device flow.
    pub client_id: String,
    /// Provider name written to `config.toml`.
    pub provider: String,
    /// `--model`: select this model.
    pub model: Option<String>,
    /// The config file to update.
    pub config_path: PathBuf,
    /// Added to the poll interval on `slow_down` (RFC 8628: 5 s).
    pub slow_down_step: Duration,
    /// The shortest poll interval, whatever the server says (an `interval` of 0 would
    /// otherwise poll in a tight loop).
    pub min_interval: Duration,
}

/// The first poll interval: the server's `interval`, at least `floor`.
pub fn poll_interval(server_secs: u64, floor: Duration) -> Duration {
    Duration::from_secs(server_secs).max(floor)
}

/// What a login did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginOutcome {
    /// Who logged in.
    pub email: String,
    /// Model selected in `config.toml`, if any.
    pub model: Option<String>,
    /// Number of client-visible flags fetched (`None`: fetching failed).
    pub flags: Option<usize>,
}

/// Runs the device flow, stores the tokens, fetches the flags and models, and updates
/// `config.toml`. `choose` picks a model when the server offers several and none was given.
#[allow(clippy::too_many_lines)] // one linear flow: code, poll, store, flags, model
pub async fn login(
    home: &Path,
    options: &LoginOptions,
    current: &AgentConfig,
    out: &mut dyn Write,
    choose: &mut dyn FnMut(&[String]) -> Option<String>,
) -> Result<LoginOutcome, CliError> {
    let client = ServerClient::new(options.server.clone())?;
    let code = client.device_code(&options.client_id).await?;
    let say = |out: &mut dyn Write, text: String| {
        let _ = writeln!(out, "{text}");
        let _ = out.flush();
    };
    say(
        out,
        format!(
            "To log in, open {} and enter the code {}",
            code.verification_uri, code.user_code
        ),
    );
    if let Some(complete) = &code.verification_uri_complete {
        say(out, format!("(or open {complete})"));
    }
    say(
        out,
        "Only approve it if you started this login yourself. Waiting...".into(),
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(code.expires_in.max(1));
    let mut interval = poll_interval(code.interval, options.min_interval);
    let token = loop {
        tokio::time::sleep(interval).await;
        if tokio::time::Instant::now() > deadline {
            return Err(CliError::Server(
                "the code expired; run `manthan login` again".into(),
            ));
        }
        match client
            .poll_token(&options.client_id, &code.device_code)
            .await?
        {
            Poll::Token(token) => break token,
            Poll::Pending => {}
            Poll::SlowDown => interval += options.slow_down_step,
            Poll::Failed(message) => return Err(CliError::Server(message)),
        }
    };

    let mut login = Login::from_response(&token, None);
    if login.user.email.is_empty()
        && let Ok(user) = client.me(&login.access_token).await
    {
        login.user = user;
    }
    credentials::put(home, &options.server, login.clone())?;

    let flags = match flags::fetch(home, &options.server, &login.access_token).await {
        Ok(cache) => Some(cache.flags.len()),
        Err(e) => {
            say(out, format!("warning: could not fetch server flags: {e}"));
            None
        }
    };

    let models = match client.models(&login.access_token).await {
        Ok(models) => models,
        Err(e) => {
            say(out, format!("warning: could not list models: {e}"));
            Vec::new()
        }
    };
    let keep_current = current.model.as_ref().is_some_and(|m| {
        m.provider != options.provider || models.is_empty() || models.contains(&m.model)
    });
    let model = if let Some(m) = &options.model {
        if !models.is_empty() && !models.contains(m) {
            say(
                out,
                format!("warning: the server does not list model {m}; using it anyway"),
            );
        }
        Some(m.clone())
    } else if keep_current || models.is_empty() {
        None
    } else if models.len() == 1 {
        Some(models[0].clone())
    } else {
        choose(&models)
    };
    apply_login(
        &options.config_path,
        &LoginUpdate {
            server: options.server.clone(),
            provider: options.provider.clone(),
            model: model.clone(),
            replace_model: model.is_some(),
        },
    )?;
    let selected = model.or_else(|| {
        current
            .model
            .as_ref()
            .filter(|m| m.provider == options.provider)
            .map(|m| m.model.clone())
    });
    say(
        out,
        format!(
            "Logged in to {} as {}.{}",
            credentials::server_key(&options.server),
            if login.user.email.is_empty() {
                "(unknown user)"
            } else {
                &login.user.email
            },
            selected
                .as_ref()
                .map(|m| format!(" Model: {}/{m}.", options.provider))
                .unwrap_or_default()
        ),
    );
    Ok(LoginOutcome {
        email: login.user.email,
        model: selected,
        flags,
    })
}

/// Forgets the login for `server` and revokes it on the server (a failure there is a
/// warning: the local tokens are gone either way).
pub async fn logout(home: &Path, server: &Url, out: &mut dyn Write) -> Result<bool, CliError> {
    let Some(login) = credentials::remove(home, server)? else {
        let _ = writeln!(out, "Not logged in to {}.", credentials::server_key(server));
        return Ok(false);
    };
    if let Some(refresh) = &login.refresh_token {
        let revoked = match ServerClient::new(server.clone()) {
            Ok(client) => client.logout(refresh).await,
            Err(e) => Err(e),
        };
        if let Err(e) = revoked {
            let _ = writeln!(out, "warning: the server did not confirm the logout: {e}");
        }
    }
    let _ = writeln!(out, "Logged out of {}.", credentials::server_key(server));
    Ok(true)
}

/// Lines for `manthan status`. Reads only local files (no network).
pub fn status(
    home: &Path,
    config_path: &Path,
    config: &AgentConfig,
    project: Option<&crate::project::Project>,
) -> Result<Vec<String>, CliError> {
    let mut lines = vec![
        format!("manthan {}", env!("CARGO_PKG_VERSION")),
        format!("home:     {}", home.display()),
        format!(
            "config:   {}{}",
            config_path.display(),
            if config_path.exists() {
                ""
            } else {
                " (not created yet)"
            }
        ),
    ];
    match &config.server.url {
        Some(url) => {
            lines.push(format!("server:   {}", credentials::server_key(url)));
            match credentials::get(home, url)? {
                Some(login) => {
                    let expiry = if login.expires_at == 0 {
                        String::new()
                    } else if login.expires_at > now_ms() {
                        format!(
                            ", access token valid for {} s",
                            (login.expires_at - now_ms()) / 1000
                        )
                    } else {
                        ", access token expired (refreshed on next use)".into()
                    };
                    lines.push(format!(
                        "login:    {}{expiry}",
                        if login.user.email.is_empty() {
                            "logged in"
                        } else {
                            &login.user.email
                        }
                    ));
                }
                None => lines.push("login:    not logged in (run `manthan login`)".into()),
            }
            let cache = FlagsCache::load(home, Some(url));
            if cache.fetched_at > 0 {
                lines.push(format!(
                    "flags:    {} cached, {} s old",
                    cache.flags.len(),
                    (now_ms() - cache.fetched_at) / 1000
                ));
            } else {
                lines.push("flags:    none cached".into());
            }
        }
        None => lines.push("server:   none (run `manthan login <server-url>`)".into()),
    }
    lines.push(format!(
        "model:    {}",
        config
            .model
            .as_ref()
            .map_or_else(|| "none selected".to_owned(), model_label)
    ));
    let providers: Vec<_> = config.providers.keys().cloned().collect();
    lines.push(format!(
        "providers: {}",
        if providers.is_empty() {
            "none".to_owned()
        } else {
            providers.join(", ")
        }
    ));
    if let Some(project) = project {
        lines.push(format!("project:  {}", project.root.display()));
        let state = trust::state(home, &project.root)?;
        lines.push(format!(
            "settings: {}",
            match state {
                trust::TrustState::NothingToTrust => "no project settings files",
                trust::TrustState::Decided(true) => "project settings trusted",
                trust::TrustState::Decided(false) => "project settings not trusted (only tighten)",
                trust::TrustState::Unknown => "project settings not yet trusted (only tighten)",
            }
        ));
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_interval_has_a_floor() {
        let floor = Duration::from_secs(1);
        for (server, want) in [(0, 1), (1, 1), (5, 5), (30, 30)] {
            assert_eq!(
                poll_interval(server, floor),
                Duration::from_secs(want),
                "server interval {server}"
            );
        }
    }
}
