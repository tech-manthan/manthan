//! OpenID Connect (authorization code flow with PKCE) and GitHub-style OAuth 2.0 sign-in, the
//! [`IdentityProvider`]s of every social and company provider except SAML and LDAP.
//!
//! OIDC: discovery from `{issuer}/.well-known/openid-configuration`, the code exchanged at the
//! token endpoint, and the ID token checked here: signature against the issuer's JWKS (RS256,
//! ES256, EdDSA), `iss`, `aud`/`azp`, `exp`, `nonce`. The provider's own tokens are dropped after
//! the sign-in. Presets fill in issuer and claim names (Google, Microsoft, Entra, Apple, GitLab,
//! Keycloak, Zitadel, Authentik). Apple's client secret is a short-lived ES256 JWT signed with the
//! key the admin entered.
//!
//! Every URL comes from the provider's settings or its discovery document. Plain `http://` is
//! accepted only for loopback hosts (local test providers).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use aws_lc_rs::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use manthan_config::Secret;
use manthan_db::IdpKind;
use manthan_protocol::time::{Clock, UnixMillis};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::identity::{
    AuthorizationStart, CallbackParams, ExternalIdentity, IdentityError, IdentityProvider,
    PendingLogin,
};
use crate::secrets::new_token;

/// Largest provider answer read.
const MAX_BODY: usize = 1 << 20;
/// How long discovery and keys are kept.
const CACHE_FOR: Duration = Duration::from_hours(1);
/// Clock difference allowed on `exp` and `iat`.
const LEEWAY_SECS: i64 = 120;

type Result<T> = std::result::Result<T, IdentityError>;

fn misconfigured(what: &str) -> IdentityError {
    IdentityError::Misconfigured(what.to_owned())
}

/// `https`, or `http` to a loopback host.
pub fn check_endpoint(url: &Url) -> Result<()> {
    let loopback = match url.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    match url.scheme() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        _ => Err(misconfigured("provider URLs must use https")),
    }
}

fn parse_url(text: &str, what: &str) -> Result<Url> {
    let url = Url::parse(text).map_err(|_| misconfigured(&format!("{what} is not a URL")))?;
    check_endpoint(&url)?;
    Ok(url)
}

/// Reads a JSON answer of at most [`MAX_BODY`] bytes.
async fn read_json(response: reqwest::Response) -> Result<Value> {
    let status = response.status();
    let mut response = response;
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| IdentityError::Unavailable(e.without_url().to_string()))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BODY {
            return Err(IdentityError::Unavailable("answer too large".into()));
        }
    }
    if !status.is_success() {
        // Token endpoints answer `invalid_grant` for a stale or reused code.
        let error: Value = serde_json::from_slice(&body).unwrap_or_default();
        if error["error"].as_str() == Some("invalid_grant") {
            return Err(IdentityError::InvalidResponse("code"));
        }
        return Err(IdentityError::Unavailable(format!(
            "HTTP {}",
            status.as_u16()
        )));
    }
    serde_json::from_slice(&body).map_err(|_| IdentityError::InvalidResponse("json"))
}

async fn send(request: reqwest::RequestBuilder) -> Result<Value> {
    let response = request
        .send()
        .await
        .map_err(|e| IdentityError::Unavailable(e.without_url().to_string()))?;
    read_json(response).await
}

fn form(pairs: &[(&str, &str)]) -> String {
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        out.append_pair(k, v);
    }
    out.finish()
}

fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn new_pending(nonce: bool) -> PendingLogin {
    PendingLogin {
        state: new_token().into_inner(),
        nonce: nonce.then(|| new_token().into_inner()),
        pkce_verifier: Some(new_token().into_inner()),
        request_id: None,
    }
}

/// The checks every callback needs: an error from the provider, and the state.
fn callback_code<'a>(pending: &PendingLogin, callback: &'a CallbackParams) -> Result<&'a str> {
    let get = |k: &str| callback.0.get(k).map(String::as_str);
    if let Some(error) = get("error") {
        return Err(match error {
            "access_denied" | "consent_required" | "login_required" | "user_cancelled_login" => {
                IdentityError::Denied
            }
            _ => IdentityError::InvalidResponse("error"),
        });
    }
    let state = get("state").ok_or(IdentityError::InvalidResponse("state"))?;
    if !crate::ct_eq(state, &pending.state) {
        return Err(IdentityError::InvalidResponse("state"));
    }
    get("code")
        .filter(|c| !c.is_empty() && c.len() <= 4096)
        .ok_or(IdentityError::InvalidResponse("code"))
}

/// The email-domain rule shared by OIDC and OAuth providers.
fn domain_allowed(settings: &Value, email: &str) -> bool {
    let Some(domains) = settings["allowed_email_domains"].as_array() else {
        return true;
    };
    if domains.is_empty() {
        return true;
    }
    let Some((_, domain)) = email.rsplit_once('@') else {
        return false;
    };
    domains
        .iter()
        .filter_map(Value::as_str)
        .any(|d| d.trim_start_matches('@').eq_ignore_ascii_case(domain))
}

fn text_list(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .take(500)
            .collect(),
        Value::String(s) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// `true`, or the string `"true"` (Apple).
fn truthy(value: &Value) -> bool {
    value.as_bool() == Some(true) || value.as_str() == Some("true")
}

// --- JWT -----------------------------------------------------------------------------------------

/// A JSON Web Key that can check signatures.
enum Jwk {
    Rsa { n: Vec<u8>, e: Vec<u8> },
    P256(Vec<u8>),
    Ed25519(Vec<u8>),
}

fn jwk_from(key: &Value) -> Option<Jwk> {
    let b = |k: &str| URL_SAFE_NO_PAD.decode(key[k].as_str()?).ok();
    match (key["kty"].as_str()?, key["crv"].as_str()) {
        ("RSA", _) => Some(Jwk::Rsa {
            n: b("n")?,
            e: b("e")?,
        }),
        ("EC", Some("P-256")) => {
            let mut point = vec![4];
            point.extend(b("x")?);
            point.extend(b("y")?);
            Some(Jwk::P256(point))
        }
        ("OKP", Some("Ed25519")) => Some(Jwk::Ed25519(b("x")?)),
        _ => None,
    }
}

fn verify_jws(alg: &str, key: &Jwk, signed: &[u8], sig: &[u8]) -> bool {
    match (alg, key) {
        ("RS256", Jwk::Rsa { n, e }) => RsaPublicKeyComponents { n, e }
            .verify(&signature::RSA_PKCS1_2048_8192_SHA256, signed, sig)
            .is_ok(),
        ("ES256", Jwk::P256(point)) => {
            UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point)
                .verify(signed, sig)
                .is_ok()
        }
        ("EdDSA", Jwk::Ed25519(x)) => UnparsedPublicKey::new(&signature::ED25519, x)
            .verify(signed, sig)
            .is_ok(),
        _ => false,
    }
}

/// Header and claims of a compact JWS, unchecked.
struct Jws<'a> {
    header: Value,
    claims: Value,
    signed: &'a [u8],
    signature: Vec<u8>,
}

fn split_jws(token: &str) -> Result<Jws<'_>> {
    let bad = IdentityError::InvalidResponse("id_token");
    let mut parts = token.splitn(3, '.');
    let (Some(h), Some(c), Some(s)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(bad);
    };
    let json = |part: &str| -> Result<Value> {
        let bytes = URL_SAFE_NO_PAD.decode(part).map_err(|_| bad.clone())?;
        serde_json::from_slice(&bytes).map_err(|_| bad.clone())
    };
    Ok(Jws {
        header: json(h)?,
        claims: json(c)?,
        signed: &token.as_bytes()[..h.len() + 1 + c.len()],
        signature: URL_SAFE_NO_PAD.decode(s).map_err(|_| bad.clone())?,
    })
}

/// Signs a compact ES256 JWS with a PKCS#8 key (PEM or base64 DER): Apple's client secret.
fn es256_jwt(private_key: &str, kid: &str, claims: &Value) -> Result<String> {
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    let body: String = private_key
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect::<String>()
        .split_whitespace()
        .collect();
    let der = STANDARD
        .decode(body)
        .map_err(|_| misconfigured("the private key is not PEM"))?;
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der)
        .map_err(|_| misconfigured("the private key is not a P-256 PKCS#8 key"))?;
    let header = json!({"alg": "ES256", "kid": kid});
    let mut token = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let rng = aws_lc_rs::rand::SystemRandom::new();
    let sig = key
        .sign(&rng, token.as_bytes())
        .map_err(|_| misconfigured("signing failed"))?;
    token.push('.');
    token.push_str(&URL_SAFE_NO_PAD.encode(sig.as_ref()));
    Ok(token)
}

// --- OIDC ----------------------------------------------------------------------------------------

/// Built-in endpoints and claim names of a preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OidcFlavor {
    /// Any issuer.
    Generic,
    /// Google accounts.
    Google,
    /// Microsoft accounts and work accounts (`tenant`, default `common`).
    Microsoft,
    /// Sign in with Apple.
    Apple,
    /// gitlab.com or a self-managed GitLab.
    GitLab,
}

/// The parts of `identity_providers.settings` an OIDC provider uses.
#[derive(Clone, Debug)]
pub struct OidcSettings {
    /// The issuer; discovery is read from it.
    pub issuer: Url,
    /// OAuth client id.
    pub client_id: String,
    /// Space-separated scopes.
    pub scopes: String,
    /// Claim with the email.
    pub email_claim: String,
    /// Claim with the name.
    pub name_claim: String,
    /// Claim with the groups (may be absent).
    pub groups_claim: String,
    /// The provider's addresses count as verified even without `email_verified`.
    pub trust_email: bool,
    /// Raw settings, for `allowed_email_domains`.
    pub raw: Value,
    /// The preset.
    pub flavor: OidcFlavor,
}

impl OidcSettings {
    /// Reads settings with the preset's defaults.
    pub fn parse(settings: &Value, flavor: OidcFlavor) -> Result<Self> {
        let s = |k: &str| {
            settings[k]
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
        };
        let claims = &settings["claims"];
        let claim = |k: &str, default: &str| {
            claims[k]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or(default)
                .to_owned()
        };
        let tenant = s("tenant").unwrap_or("common");
        let issuer = match (flavor, s("issuer")) {
            (_, Some(issuer)) => issuer.to_owned(),
            (OidcFlavor::Google, None) => "https://accounts.google.com".to_owned(),
            (OidcFlavor::Apple, None) => "https://appleid.apple.com".to_owned(),
            (OidcFlavor::GitLab, None) => "https://gitlab.com".to_owned(),
            (OidcFlavor::Microsoft, None) => {
                if !tenant
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
                {
                    return Err(misconfigured("tenant is not a tenant id or domain"));
                }
                format!("https://login.microsoftonline.com/{tenant}/v2.0")
            }
            (OidcFlavor::Generic, None) => return Err(misconfigured("issuer is required")),
        };
        let client_id = s("client_id").ok_or_else(|| misconfigured("client_id is required"))?;
        let default_groups = match flavor {
            OidcFlavor::GitLab => "groups_direct",
            _ => "groups",
        };
        let default_scopes = match flavor {
            OidcFlavor::Apple => "openid email name",
            _ => "openid email profile",
        };
        let scopes = s("scopes").unwrap_or(default_scopes);
        if !scopes.split_whitespace().any(|s| s == "openid") {
            return Err(misconfigured("scopes must include openid"));
        }
        Ok(Self {
            issuer: parse_url(issuer.trim_end_matches('/'), "issuer")?,
            client_id: client_id.to_owned(),
            scopes: scopes.to_owned(),
            email_claim: claim("email", "email"),
            name_claim: claim("name", "name"),
            groups_claim: claim("groups", default_groups),
            trust_email: settings["trust_email"].as_bool().unwrap_or(false),
            raw: settings.clone(),
            flavor,
        })
    }
}

#[derive(Clone, Debug)]
struct Discovery {
    issuer: String,
    authorization_endpoint: Url,
    token_endpoint: Url,
    jwks_uri: Url,
    userinfo_endpoint: Option<Url>,
    basic_auth: bool,
}

struct Cached<T> {
    value: T,
    at: UnixMillis,
}

/// One OpenID Connect provider.
pub struct OidcProvider {
    slug: String,
    settings: OidcSettings,
    client_secret: Option<Secret<String>>,
    http: reqwest::Client,
    clock: Arc<dyn Clock>,
    discovery: Mutex<Option<Cached<Discovery>>>,
    keys: Mutex<Option<Cached<Value>>>,
}

impl std::fmt::Debug for OidcProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcProvider")
            .field("slug", &self.slug)
            .field("issuer", &self.settings.issuer.as_str())
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl OidcProvider {
    /// A provider; nothing is fetched until the first sign-in.
    pub fn new(
        slug: &str,
        settings: OidcSettings,
        client_secret: Option<Secret<String>>,
        http: reqwest::Client,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            slug: slug.to_owned(),
            settings,
            client_secret,
            http,
            clock,
            discovery: Mutex::new(None),
            keys: Mutex::new(None),
        }
    }

    fn fresh(&self, at: UnixMillis) -> bool {
        at.saturating_add(CACHE_FOR) > self.clock.now()
    }

    async fn discovery(&self) -> Result<Discovery> {
        if let Some(c) = lock(&self.discovery).as_ref().filter(|c| self.fresh(c.at)) {
            return Ok(c.value.clone());
        }
        let url = format!(
            "{}/.well-known/openid-configuration",
            self.settings.issuer.as_str().trim_end_matches('/')
        );
        let doc = send(self.http.get(url)).await?;
        let url_of = |k: &str| -> Result<Url> {
            let text = doc[k]
                .as_str()
                .ok_or(IdentityError::InvalidResponse("discovery"))?;
            parse_url(text, k)
        };
        let methods = text_list(&doc["token_endpoint_auth_methods_supported"]);
        let discovery = Discovery {
            issuer: doc["issuer"]
                .as_str()
                .ok_or(IdentityError::InvalidResponse("discovery"))?
                .to_owned(),
            authorization_endpoint: url_of("authorization_endpoint")?,
            token_endpoint: url_of("token_endpoint")?,
            jwks_uri: url_of("jwks_uri")?,
            userinfo_endpoint: url_of("userinfo_endpoint").ok(),
            basic_auth: methods.is_empty() || methods.iter().any(|m| m == "client_secret_basic"),
        };
        *lock(&self.discovery) = Some(Cached {
            value: discovery.clone(),
            at: self.clock.now(),
        });
        Ok(discovery)
    }

    async fn key(&self, discovery: &Discovery, kid: Option<&str>, alg: &str) -> Result<Jwk> {
        let pick = |set: &Value| -> Option<Jwk> {
            let keys = set["keys"].as_array()?;
            keys.iter()
                .filter(|k| k["use"].as_str().is_none_or(|u| u == "sig"))
                .filter(|k| kid.is_none_or(|kid| k["kid"].as_str() == Some(kid)))
                .filter(|k| k["alg"].as_str().is_none_or(|a| a == alg))
                .find_map(jwk_from)
        };
        let cached = lock(&self.keys)
            .as_ref()
            .filter(|c| self.fresh(c.at))
            .map(|c| c.value.clone());
        if let Some(key) = cached.as_ref().and_then(pick) {
            return Ok(key);
        }
        // An unknown kid: the issuer may have rotated its keys.
        let set = send(self.http.get(discovery.jwks_uri.clone())).await?;
        *lock(&self.keys) = Some(Cached {
            value: set.clone(),
            at: self.clock.now(),
        });
        pick(&set).ok_or(IdentityError::InvalidResponse("signing_key"))
    }

    fn client_secret(&self) -> Result<Option<String>> {
        if self.settings.flavor != OidcFlavor::Apple {
            return Ok(self.client_secret.as_ref().map(|s| s.expose().clone()));
        }
        let raw = &self.settings.raw;
        let (team, kid) = (raw["team_id"].as_str(), raw["key_id"].as_str());
        let (Some(team), Some(kid), Some(key)) = (team, kid, self.client_secret.as_ref()) else {
            return Err(misconfigured(
                "Apple needs team_id, key_id and the private key",
            ));
        };
        let now = self.clock.now().as_secs();
        let claims = json!({
            "iss": team, "iat": now, "exp": now + 300,
            "aud": "https://appleid.apple.com", "sub": self.settings.client_id,
        });
        es256_jwt(key.expose(), kid, &claims).map(Some)
    }

    async fn check_id_token(
        &self,
        discovery: &Discovery,
        token: &str,
        pending: &PendingLogin,
    ) -> Result<Value> {
        let jws = split_jws(token)?;
        let alg = jws.header["alg"].as_str().unwrap_or_default();
        if !matches!(alg, "RS256" | "ES256" | "EdDSA") {
            return Err(IdentityError::InvalidResponse("alg"));
        }
        let key = self.key(discovery, jws.header["kid"].as_str(), alg).await?;
        if !verify_jws(alg, &key, jws.signed, &jws.signature) {
            return Err(IdentityError::InvalidResponse("signature"));
        }
        let claims = jws.claims;
        // Multi-tenant Microsoft issuers carry the tenant of the signed-in account; a token
        // without a plain tenant id cannot match such an issuer.
        let expected = if discovery.issuer.contains("{tenantid}") {
            let tid = claims["tid"].as_str().filter(|t| {
                !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
            let Some(tid) = tid else {
                return Err(IdentityError::InvalidResponse("iss"));
            };
            discovery.issuer.replace("{tenantid}", tid)
        } else {
            discovery.issuer.clone()
        };
        if claims["iss"].as_str() != Some(expected.as_str()) {
            return Err(IdentityError::InvalidResponse("iss"));
        }
        let audiences = text_list(&claims["aud"]);
        let client = &self.settings.client_id;
        if !audiences.contains(client) {
            return Err(IdentityError::InvalidResponse("aud"));
        }
        if audiences.len() > 1 && claims["azp"].as_str() != Some(client.as_str()) {
            return Err(IdentityError::InvalidResponse("azp"));
        }
        let now = self.clock.now().as_secs();
        let exp = claims["exp"].as_i64().unwrap_or(0);
        if exp + LEEWAY_SECS < now {
            return Err(IdentityError::InvalidResponse("exp"));
        }
        if claims["iat"]
            .as_i64()
            .is_some_and(|iat| iat - LEEWAY_SECS > now)
        {
            return Err(IdentityError::InvalidResponse("iat"));
        }
        let nonce_ok = match (&pending.nonce, claims["nonce"].as_str()) {
            (Some(want), Some(got)) => crate::ct_eq(want, got),
            (None, _) => true,
            (Some(_), None) => false,
        };
        if !nonce_ok {
            return Err(IdentityError::InvalidResponse("nonce"));
        }
        Ok(claims)
    }
}

#[async_trait]
impl IdentityProvider for OidcProvider {
    fn slug(&self) -> &str {
        &self.slug
    }

    fn kind(&self) -> IdpKind {
        IdpKind::Oidc
    }

    async fn start(&self, redirect_uri: &Url) -> Result<AuthorizationStart> {
        let discovery = self.discovery().await?;
        let pending = new_pending(true);
        let mut to = discovery.authorization_endpoint;
        {
            let mut q = to.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", &self.settings.client_id)
                .append_pair("redirect_uri", redirect_uri.as_str())
                .append_pair("scope", &self.settings.scopes)
                .append_pair("state", &pending.state)
                .append_pair("nonce", pending.nonce.as_deref().unwrap_or_default());
            if let Some(verifier) = &pending.pkce_verifier {
                q.append_pair("code_challenge", &pkce_challenge(verifier))
                    .append_pair("code_challenge_method", "S256");
            }
            // Apple sends the name only with a form post.
            if self.settings.flavor == OidcFlavor::Apple {
                q.append_pair("response_mode", "form_post");
            }
        }
        Ok(AuthorizationStart {
            redirect_to: to,
            pending,
        })
    }

    async fn finish(
        &self,
        redirect_uri: &Url,
        pending: &PendingLogin,
        callback: &CallbackParams,
    ) -> Result<ExternalIdentity> {
        let code = callback_code(pending, callback)?;
        let discovery = self.discovery().await?;
        let secret = self.client_secret()?;
        let mut pairs = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri.as_str()),
        ];
        if let Some(verifier) = &pending.pkce_verifier {
            pairs.push(("code_verifier", verifier));
        }
        let client_id = self.settings.client_id.as_str();
        let mut request = self
            .http
            .post(discovery.token_endpoint.clone())
            .header("accept", "application/json")
            .header("content-type", "application/x-www-form-urlencoded");
        match (&secret, discovery.basic_auth) {
            (Some(secret), true) => request = request.basic_auth(client_id, Some(secret)),
            (Some(secret), false) => {
                pairs.push(("client_id", client_id));
                pairs.push(("client_secret", secret));
            }
            (None, _) => pairs.push(("client_id", client_id)),
        }
        let tokens = send(request.body(form(&pairs))).await?;
        let id_token = tokens["id_token"]
            .as_str()
            .ok_or(IdentityError::InvalidResponse("id_token"))?;
        let mut claims = self.check_id_token(&discovery, id_token, pending).await?;
        let s = &self.settings;
        if claims[&s.email_claim].as_str().is_none()
            && let (Some(userinfo), Some(access)) = (
                discovery.userinfo_endpoint.as_ref(),
                tokens["access_token"].as_str(),
            )
        {
            let info = send(self.http.get(userinfo.clone()).bearer_auth(access)).await?;
            // The answer must be about the same person.
            if info["sub"] != claims["sub"] {
                return Err(IdentityError::InvalidResponse("userinfo"));
            }
            if let (Value::Object(c), Value::Object(i)) = (&mut claims, info) {
                for (k, v) in i {
                    let slot = c.entry(k).or_insert(Value::Null);
                    if slot.is_null() {
                        *slot = v;
                    }
                }
            }
        }
        let subject = claims["sub"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 255)
            .ok_or(IdentityError::InvalidResponse("sub"))?
            .to_owned();
        let email = claims[&s.email_claim]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !email.is_empty() && !domain_allowed(&s.raw, &email) {
            return Err(IdentityError::Denied);
        }
        let mut name = claims[&s.name_claim]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        // Apple's first form post has a `user` JSON with the name.
        if name.is_empty()
            && let Some(user) = callback.0.get("user")
            && let Ok(user) = serde_json::from_str::<Value>(user)
        {
            let part = |k: &str| user["name"][k].as_str().unwrap_or_default().to_owned();
            format!("{} {}", part("firstName"), part("lastName"))
                .trim()
                .clone_into(&mut name);
        }
        Ok(ExternalIdentity {
            subject,
            email_verified: !email.is_empty()
                && (s.trust_email || truthy(&claims["email_verified"])),
            email,
            display_name: name,
            groups: text_list(&claims[&s.groups_claim]),
        })
    }

    async fn authenticate_password(
        &self,
        _username: &str,
        _password: &Secret<String>,
    ) -> Result<ExternalIdentity> {
        Err(IdentityError::Unsupported)
    }
}

// --- GitHub --------------------------------------------------------------------------------------

/// GitHub (github.com or GitHub Enterprise Server) through OAuth 2.0 and its REST API: the
/// subject is the numeric account id, the email the primary verified address, the groups the
/// organisations the account is in.
pub struct GitHubProvider {
    slug: String,
    client_id: String,
    client_secret: Option<Secret<String>>,
    web: Url,
    api: Url,
    raw: Value,
    http: reqwest::Client,
}

impl std::fmt::Debug for GitHubProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHubProvider")
            .field("slug", &self.slug)
            .finish_non_exhaustive()
    }
}

impl GitHubProvider {
    /// From settings: `client_id`, optional `web_url` and `api_url` (GitHub Enterprise),
    /// `allowed_orgs`, `allowed_email_domains`.
    pub fn new(
        slug: &str,
        settings: &Value,
        client_secret: Option<Secret<String>>,
        http: reqwest::Client,
    ) -> Result<Self> {
        let s = |k: &str, d: &str| {
            settings[k]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or(d)
                .trim_end_matches('/')
                .to_owned()
        };
        let client_id = s("client_id", "");
        if client_id.is_empty() {
            return Err(misconfigured("client_id is required"));
        }
        Ok(Self {
            slug: slug.to_owned(),
            client_id,
            client_secret,
            web: parse_url(
                &format!("{}/", s("web_url", "https://github.com")),
                "web_url",
            )?,
            api: parse_url(
                &format!("{}/", s("api_url", "https://api.github.com")),
                "api_url",
            )?,
            raw: settings.clone(),
            http,
        })
    }

    fn api(&self, path: &str, token: &str) -> Result<reqwest::RequestBuilder> {
        let url = self.api.join(path).map_err(|_| misconfigured("api_url"))?;
        Ok(self
            .http
            .get(url)
            .bearer_auth(token)
            .header("accept", "application/vnd.github+json")
            .header("user-agent", "manthan-server"))
    }
}

#[async_trait]
impl IdentityProvider for GitHubProvider {
    fn slug(&self) -> &str {
        &self.slug
    }

    fn kind(&self) -> IdpKind {
        IdpKind::OAuth
    }

    async fn start(&self, redirect_uri: &Url) -> Result<AuthorizationStart> {
        let pending = new_pending(false);
        let mut to = self
            .web
            .join("login/oauth/authorize")
            .map_err(|_| misconfigured("web_url"))?;
        let wants_orgs = self.raw["allowed_orgs"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
            || self.raw["group_roles"]
                .as_array()
                .is_some_and(|a| !a.is_empty());
        let scope = if wants_orgs {
            "read:user user:email read:org"
        } else {
            "read:user user:email"
        };
        to.query_pairs_mut()
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", redirect_uri.as_str())
            .append_pair("scope", scope)
            .append_pair("state", &pending.state)
            .append_pair("allow_signup", "false")
            .append_pair(
                "code_challenge",
                &pkce_challenge(pending.pkce_verifier.as_deref().unwrap_or_default()),
            )
            .append_pair("code_challenge_method", "S256");
        Ok(AuthorizationStart {
            redirect_to: to,
            pending,
        })
    }

    async fn finish(
        &self,
        redirect_uri: &Url,
        pending: &PendingLogin,
        callback: &CallbackParams,
    ) -> Result<ExternalIdentity> {
        let code = callback_code(pending, callback)?;
        let secret = self
            .client_secret
            .as_ref()
            .ok_or_else(|| misconfigured("the client secret is missing"))?;
        let token_url = self
            .web
            .join("login/oauth/access_token")
            .map_err(|_| misconfigured("web_url"))?;
        let body = form(&[
            ("client_id", &self.client_id),
            ("client_secret", secret.expose()),
            ("code", code),
            ("redirect_uri", redirect_uri.as_str()),
            (
                "code_verifier",
                pending.pkce_verifier.as_deref().unwrap_or_default(),
            ),
        ]);
        let tokens = send(
            self.http
                .post(token_url)
                .header("accept", "application/json")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(body),
        )
        .await?;
        if tokens["error"].as_str() == Some("bad_verification_code") {
            return Err(IdentityError::InvalidResponse("code"));
        }
        let token = tokens["access_token"]
            .as_str()
            .ok_or(IdentityError::InvalidResponse("access_token"))?;
        let user = send(self.api("user", token)?).await?;
        let subject = user["id"]
            .as_u64()
            .ok_or(IdentityError::InvalidResponse("id"))?
            .to_string();
        let emails = send(self.api("user/emails", token)?).await?;
        let primary = emails.as_array().and_then(|list| {
            list.iter()
                .find(|e| {
                    e["primary"].as_bool() == Some(true) && e["verified"].as_bool() == Some(true)
                })
                .or_else(|| list.iter().find(|e| e["verified"].as_bool() == Some(true)))
        });
        let email = primary
            .and_then(|e| e["email"].as_str())
            .unwrap_or_default()
            .to_owned();
        if !email.is_empty() && !domain_allowed(&self.raw, &email) {
            return Err(IdentityError::Denied);
        }
        let allowed = text_list(&self.raw["allowed_orgs"]);
        let mut groups = Vec::new();
        if !allowed.is_empty() || self.raw["group_roles"].is_array() {
            let orgs = send(self.api("user/orgs", token)?).await?;
            groups = orgs
                .as_array()
                .map(|o| {
                    o.iter()
                        .filter_map(|o| o["login"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
        }
        if !allowed.is_empty()
            && !groups
                .iter()
                .any(|g| allowed.iter().any(|a| a.eq_ignore_ascii_case(g)))
        {
            return Err(IdentityError::Denied);
        }
        let name = user["name"]
            .as_str()
            .or(user["login"].as_str())
            .unwrap_or_default()
            .to_owned();
        Ok(ExternalIdentity {
            subject,
            email_verified: !email.is_empty(),
            email,
            display_name: name,
            groups,
        })
    }

    async fn authenticate_password(
        &self,
        _username: &str,
        _password: &Secret<String>,
    ) -> Result<ExternalIdentity> {
        Err(IdentityError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_take_preset_defaults_and_refuse_plain_http() {
        let google = OidcSettings::parse(&json!({"client_id": "c"}), OidcFlavor::Google).unwrap();
        assert_eq!(google.issuer.as_str(), "https://accounts.google.com/");
        assert_eq!(google.scopes, "openid email profile");
        let ms = OidcSettings::parse(
            &json!({"client_id": "c", "tenant": "contoso.onmicrosoft.com"}),
            OidcFlavor::Microsoft,
        )
        .unwrap();
        assert_eq!(
            ms.issuer.as_str(),
            "https://login.microsoftonline.com/contoso.onmicrosoft.com/v2.0"
        );
        let gitlab = OidcSettings::parse(&json!({"client_id": "c"}), OidcFlavor::GitLab).unwrap();
        assert_eq!(gitlab.groups_claim, "groups_direct");
        for bad in [
            json!({"issuer": "https://x.test"}),
            json!({"client_id": "c"}),
            json!({"client_id": "c", "issuer": "http://idp.example.test"}),
            json!({"client_id": "c", "issuer": "https://x.test", "scopes": "email"}),
        ] {
            assert!(
                OidcSettings::parse(&bad, OidcFlavor::Generic).is_err(),
                "{bad}"
            );
        }
        let local = json!({"client_id": "c", "issuer": "http://127.0.0.1:9/realms/x"});
        assert!(OidcSettings::parse(&local, OidcFlavor::Generic).is_ok());
        let bad_tenant = json!({"client_id": "c", "tenant": "a/b"});
        assert!(OidcSettings::parse(&bad_tenant, OidcFlavor::Microsoft).is_err());
    }

    #[test]
    fn email_domains_and_claim_lists() {
        let s = json!({"allowed_email_domains": ["example.test", "@corp.test"]});
        assert!(domain_allowed(&s, "a@Example.TEST"));
        assert!(domain_allowed(&s, "a@corp.test"));
        assert!(!domain_allowed(&s, "a@other.test"));
        assert!(!domain_allowed(&s, "nodomain"));
        assert!(domain_allowed(&json!({}), "a@any.test"));
        assert_eq!(text_list(&json!(["a", 1, null])), ["a", "1"]);
        assert_eq!(text_list(&json!("solo")), ["solo"]);
        assert!(truthy(&json!("true")) && truthy(&json!(true)) && !truthy(&json!("false")));
    }

    #[test]
    fn apple_client_secrets_are_es256_jwts() {
        use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
        let rng = aws_lc_rs::rand::SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            STANDARD.encode(pkcs8.as_ref())
        );
        let token = es256_jwt(&pem, "KID", &json!({"iss": "TEAM"})).unwrap();
        let jws = split_jws(&token).unwrap();
        assert_eq!(jws.header["kid"], "KID");
        assert_eq!(jws.claims["iss"], "TEAM");
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap();
        let key = Jwk::P256(pair.public_key().as_ref().to_vec());
        assert!(verify_jws("ES256", &key, jws.signed, &jws.signature));
        assert!(!verify_jws("RS256", &key, jws.signed, &jws.signature));
        assert!(es256_jwt("junk", "K", &json!({})).is_err());
    }
}
