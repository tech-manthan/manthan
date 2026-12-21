use std::net::IpAddr;
use std::time::Duration;

use async_trait::async_trait;
use manthan_config::Secret;
use serde::Deserialize;
use serde_json::json;
use url::Url;

/// Checks CAPTCHA tokens with the provider.
#[async_trait]
pub trait CaptchaVerifier: Send + Sync + 'static {
    /// `Ok(true)` = human. The caller treats `Err` as a failed check (fail closed).
    async fn verify(&self, token: &str, client_ip: Option<IpAddr>) -> Result<bool, CaptchaError>;
}

/// Why a token could not be checked. The client always gets `captcha_failed`.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum CaptchaError {
    /// Network error or timeout talking to the provider.
    #[error("transport: {0}")]
    Transport(String),
    /// Not JSON, or an unexpected body.
    #[error("bad response: {0}")]
    BadResponse(String),
    /// CAPTCHA is on but there is no secret; startup should have refused.
    #[error("not configured")]
    NotConfigured,
}

/// Cloudflare Turnstile. The secret goes only into the request body.
#[derive(Debug)]
pub struct TurnstileVerifier {
    endpoint: Url,
    secret: Option<Secret<String>>,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct SiteverifyResponse {
    success: bool,
}

impl TurnstileVerifier {
    /// Cloudflare's fixed verification address. Pass it to [`TurnstileVerifier::new`] in `serve`;
    /// tests pass a local stub.
    pub const SITEVERIFY_URL: &str = "https://challenges.cloudflare.com/turnstile/v0/siteverify";
    /// A reasonable `timeout`.
    pub const TIMEOUT: Duration = Duration::from_secs(5);
    /// Longest token that Turnstile issues.
    const MAX_TOKEN_LEN: usize = 2048;

    /// Without a secret, every check fails with [`CaptchaError::NotConfigured`].
    pub fn new(
        endpoint: Url,
        secret: Option<Secret<String>>,
        timeout: Duration,
    ) -> Result<Self, CaptchaError> {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            // The body holds the secret: never send it anywhere else.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(transport)?;
        Ok(Self {
            endpoint,
            secret: secret.filter(|s| !s.expose().is_empty()),
            http,
        })
    }
}

fn transport(error: reqwest::Error) -> CaptchaError {
    CaptchaError::Transport(error.without_url().to_string())
}

#[async_trait]
impl CaptchaVerifier for TurnstileVerifier {
    async fn verify(&self, token: &str, client_ip: Option<IpAddr>) -> Result<bool, CaptchaError> {
        let secret = self.secret.as_ref().ok_or(CaptchaError::NotConfigured)?;
        if token.is_empty() || token.len() > Self::MAX_TOKEN_LEN {
            return Ok(false);
        }
        let body = json!({"secret": secret.expose(), "response": token, "remoteip": client_ip});
        let response = self.http.post(self.endpoint.clone()).json(&body).send();
        let response = response.await.map_err(transport)?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(CaptchaError::BadResponse(format!("status {status}")));
        }
        let parsed: SiteverifyResponse = response.json().await.map_err(|e| {
            if e.is_timeout() {
                transport(e)
            } else {
                CaptchaError::BadResponse("not the documented JSON".to_owned())
            }
        })?;
        Ok(parsed.success)
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    /// A one-shot HTTP server on loopback. `None` = accept and never answer.
    async fn stub(answer: Option<&'static str>) -> (Url, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let url = Url::parse(&format!("http://{address}/siteverify")).unwrap();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"}") {
                let mut chunk = [0; 1024];
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0, "client hung up early");
                request.extend_from_slice(&chunk[..n]);
            }
            match answer {
                Some(answer) => socket.write_all(answer.as_bytes()).await.unwrap(),
                None => std::future::pending().await,
            }
            String::from_utf8(request).unwrap()
        });
        (url, task)
    }

    fn verifier(url: Url, timeout: Duration) -> TurnstileVerifier {
        let secret = Some(Secret::new("s3cr3t".to_owned()));
        TurnstileVerifier::new(url, secret, timeout).unwrap()
    }

    macro_rules! ok_json {
        ($body:literal) => {
            concat!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n",
                $body
            )
        };
    }

    #[tokio::test]
    async fn turnstile_sends_the_token_and_reads_the_verdict() {
        for (answer, verdict) in [
            (ok_json!(r#"{"success":true,"hostname":"x"}"#), Ok(true)),
            (
                ok_json!(r#"{"success":false,"error-codes":["timeout-or-duplicate"]}"#),
                Ok(false),
            ),
            (
                ok_json!("<html>"),
                Err(CaptchaError::BadResponse(
                    "not the documented JSON".to_owned(),
                )),
            ),
            (
                "HTTP/1.1 500 Oops\r\ncontent-length: 0\r\n\r\n",
                Err(CaptchaError::BadResponse("status 500".to_owned())),
            ),
        ] {
            let (url, server) = stub(Some(answer)).await;
            let verifier = verifier(url, Duration::from_secs(5));
            let ip = Some("198.51.100.7".parse().unwrap());
            assert_eq!(verifier.verify("tok", ip).await, verdict);
            let request = server.await.unwrap();
            let body = request.split_once("\r\n\r\n").unwrap().1;
            let body: serde_json::Value = serde_json::from_str(body).unwrap();
            let expected =
                json!({"secret": "s3cr3t", "response": "tok", "remoteip": "198.51.100.7"});
            assert_eq!(body, expected);
        }
    }

    /// T-EGR-02. `AuthService` turns every error into `captcha_failed`.
    #[tokio::test]
    async fn captcha_verifier_fails_closed_on_network_error() {
        let (url, server) = stub(None).await;
        let slow = verifier(url.clone(), Duration::from_millis(50));
        let error = slow.verify("tok", None).await.unwrap_err();
        assert!(matches!(error, CaptchaError::Transport(_)), "{error:?}");
        assert!(!format!("{error} {error:?} {slow:?}").contains("s3cr3t"));
        server.abort();
        let _ = server.await;
        let refused = verifier(url.clone(), Duration::from_secs(1));
        assert!(refused.verify("tok", None).await.is_err());

        let bare = TurnstileVerifier::new(url, None, Duration::from_secs(1)).unwrap();
        let error = bare.verify("tok", None).await.unwrap_err();
        assert_eq!(error, CaptchaError::NotConfigured);
    }
}
