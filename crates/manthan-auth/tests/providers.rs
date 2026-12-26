//! The provider protocols against local fakes: an in-process OpenID Connect and GitHub server
//! (axum on a loopback port, ID tokens signed with a fresh P-256 key) and a minimal LDAP server
//! speaking BER over TCP. No traffic leaves the machine.

#![allow(missing_docs)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use manthan_auth::identity::{CallbackParams, IdentityError, IdentityProvider as _};
use manthan_auth::ldap::{LdapProvider, LdapSettings};
use manthan_auth::oidc::{GitHubProvider, OidcFlavor, OidcProvider, OidcSettings};
use manthan_config::Secret;
use manthan_protocol::time::SystemClock;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

const CLIENT: &str = "manthan-test";
const SECRET: &str = "client-secret";
const CODE: &str = "good-code";

#[derive(Default)]
struct Programmed {
    /// The PKCE challenge and nonce of the last authorize request.
    challenge: String,
    nonce: String,
    /// Changes to the next ID token's claims.
    claims: Value,
}

struct Fake {
    issuer: String,
    key: EcdsaKeyPair,
    next: Mutex<Programmed>,
    /// The public key (uncompressed P-256 point) Apple's client secrets must be signed with.
    apple_key: Mutex<Vec<u8>>,
}

fn now() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

impl Fake {
    fn id_token(&self) -> String {
        let next = self.next.lock().unwrap();
        let mut claims = json!({
            "iss": self.issuer, "aud": CLIENT, "sub": "user-1", "exp": now() + 300,
            "iat": now(), "nonce": next.nonce, "email": "ada@example.test",
            "email_verified": true, "name": "Ada", "groups": ["devs"],
        });
        if let Value::Object(changes) = &next.claims {
            for (k, v) in changes {
                claims[k] = v.clone();
            }
        }
        let header = json!({"alg": "ES256", "kid": "k1", "typ": "JWT"});
        let mut token = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let sig = self
            .key
            .sign(&SystemRandom::new(), token.as_bytes())
            .unwrap();
        token.push('.');
        token.push_str(&URL_SAFE_NO_PAD.encode(sig.as_ref()));
        token
    }
}

async fn discovery(State(f): State<Arc<Fake>>) -> Json<Value> {
    let i = &f.issuer;
    Json(json!({
        "issuer": i, "authorization_endpoint": format!("{i}/authorize"),
        "token_endpoint": format!("{i}/token"), "jwks_uri": format!("{i}/jwks"),
        "userinfo_endpoint": format!("{i}/userinfo"),
        "token_endpoint_auth_methods_supported": ["client_secret_basic"],
    }))
}

async fn jwks(State(f): State<Arc<Fake>>) -> Json<Value> {
    let point = f.key.public_key().as_ref();
    Json(
        json!({"keys": [{"kty": "EC", "crv": "P-256", "kid": "k1", "use": "sig",
        "x": URL_SAFE_NO_PAD.encode(&point[1..33]), "y": URL_SAFE_NO_PAD.encode(&point[33..])}]}),
    )
}

async fn token(
    State(f): State<Arc<Fake>>,
    headers: HeaderMap,
    Form(form): Form<BTreeMap<String, String>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let refused = |e: &str| (StatusCode::BAD_REQUEST, Json(json!({"error": e})));
    let basic = format!("Basic {}", STANDARD.encode(format!("{CLIENT}:{SECRET}")));
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(basic.as_str()) {
        return Err(refused("invalid_client"));
    }
    if form.get("code").map(String::as_str) != Some(CODE) {
        return Err(refused("invalid_grant"));
    }
    let verifier = form.get("code_verifier").cloned().unwrap_or_default();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    if challenge != f.next.lock().unwrap().challenge {
        return Err(refused("invalid_grant"));
    }
    Ok(Json(
        json!({"access_token": "at", "token_type": "Bearer", "id_token": f.id_token()}),
    ))
}

async fn userinfo() -> Json<Value> {
    Json(json!({"sub": "user-1", "email": "ada@example.test", "email_verified": true}))
}

// GitHub's endpoints.
async fn gh_token(Form(form): Form<BTreeMap<String, String>>) -> Json<Value> {
    if form.get("code").map(String::as_str) == Some(CODE)
        && form.get("client_secret").map(String::as_str) == Some(SECRET)
    {
        Json(json!({"access_token": "gh-token", "token_type": "bearer"}))
    } else {
        Json(json!({"error": "bad_verification_code"}))
    }
}

fn gh_auth(headers: &HeaderMap) -> Result<(), StatusCode> {
    match headers.get("authorization").and_then(|v| v.to_str().ok()) {
        Some("Bearer gh-token") => Ok(()),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

async fn gh_user(headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    gh_auth(&headers)?;
    Ok(Json(json!({"id": 42, "login": "ada", "name": null})))
}

async fn gh_emails(headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    gh_auth(&headers)?;
    Ok(Json(json!([
        {"email": "old@example.test", "primary": false, "verified": false},
        {"email": "ada@example.test", "primary": true, "verified": true},
    ])))
}

async fn gh_orgs(headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    gh_auth(&headers)?;
    Ok(Json(json!([{"login": "acme"}])))
}

// Microsoft's endpoints: `/ms/{tenant}/v2.0`. The multi-tenant `common` issuer is a template
// with `{tenantid}`, as login.microsoftonline.com publishes it.
async fn ms_discovery(
    State(f): State<Arc<Fake>>,
    axum::extract::Path(tenant): axum::extract::Path<String>,
) -> Json<Value> {
    let i = &f.issuer;
    let shown = if tenant == "common" {
        "{tenantid}"
    } else {
        &tenant
    };
    Json(json!({
        "issuer": format!("{i}/ms/{shown}/v2.0"), "authorization_endpoint": format!("{i}/authorize"),
        "token_endpoint": format!("{i}/token"), "jwks_uri": format!("{i}/jwks"),
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
    }))
}

// Apple's endpoints: the client secret is posted in the form, and is an ES256 JWT.
async fn apple_discovery(State(f): State<Arc<Fake>>) -> Json<Value> {
    let i = &f.issuer;
    Json(json!({
        "issuer": format!("{i}/apple"), "authorization_endpoint": format!("{i}/apple/auth/authorize"),
        "token_endpoint": format!("{i}/apple/token"), "jwks_uri": format!("{i}/jwks"),
        "token_endpoint_auth_methods_supported": ["client_secret_post"],
    }))
}

async fn apple_token(
    State(f): State<Arc<Fake>>,
    Form(form): Form<BTreeMap<String, String>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let refused = |e: &str| (StatusCode::BAD_REQUEST, Json(json!({"error": e})));
    if form.get("client_id").map(String::as_str) != Some(CLIENT) {
        return Err(refused("invalid_client"));
    }
    // The client secret: header.claims.signature, signed by the team's key, for Apple.
    let secret = form.get("client_secret").cloned().unwrap_or_default();
    let parts: Vec<&str> = secret.split('.').collect();
    let [header, claims, signature] = parts[..] else {
        return Err(refused("invalid_client"));
    };
    let decode = |part: &str| URL_SAFE_NO_PAD.decode(part).unwrap_or_default();
    let header: Value = serde_json::from_slice(&decode(header)).unwrap_or_default();
    let claims: Value = serde_json::from_slice(&decode(claims)).unwrap_or_default();
    let key = aws_lc_rs::signature::UnparsedPublicKey::new(
        &aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED,
        f.apple_key.lock().unwrap().clone(),
    );
    let signed = &secret[..secret.rfind('.').unwrap()];
    let good = header["alg"] == "ES256"
        && header["kid"] == APPLE_KEY_ID
        && claims["iss"] == APPLE_TEAM
        && claims["sub"] == CLIENT
        && claims["aud"] == "https://appleid.apple.com"
        && claims["exp"].as_i64().is_some_and(|exp| exp > now())
        && key.verify(signed.as_bytes(), &decode(signature)).is_ok();
    if !good {
        return Err(refused("invalid_client"));
    }
    if form.get("code").map(String::as_str) != Some(CODE) {
        return Err(refused("invalid_grant"));
    }
    let verifier = form.get("code_verifier").cloned().unwrap_or_default();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    if challenge != f.next.lock().unwrap().challenge {
        return Err(refused("invalid_grant"));
    }
    Ok(Json(
        json!({"access_token": "at", "token_type": "Bearer", "id_token": f.id_token()}),
    ))
}

const APPLE_TEAM: &str = "TEAM123456";
const APPLE_KEY_ID: &str = "KEY1234567";

async fn fake_provider() -> Arc<Fake> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", listener.local_addr().unwrap());
    let pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
            .unwrap();
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap();
    let fake = Arc::new(Fake {
        issuer,
        key,
        next: Mutex::default(),
        apple_key: Mutex::default(),
    });
    let app = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks", get(jwks))
        .route("/token", post(token))
        .route("/userinfo", get(userinfo))
        .route("/login/oauth/access_token", post(gh_token))
        .route("/api/user", get(gh_user))
        .route("/api/user/emails", get(gh_emails))
        .route("/api/user/orgs", get(gh_orgs))
        .route(
            "/ms/{tenant}/v2.0/.well-known/openid-configuration",
            get(ms_discovery),
        )
        .route(
            "/apple/.well-known/openid-configuration",
            get(apple_discovery),
        )
        .route("/apple/token", post(apple_token))
        .with_state(Arc::clone(&fake));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    fake
}

fn query(url: &Url, key: &str) -> String {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

fn callback(pairs: &[(&str, &str)]) -> CallbackParams {
    CallbackParams(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    )
}

fn redirect() -> Url {
    Url::parse("https://manthan.test/auth/callback/corp").unwrap()
}

fn oidc(fake: &Fake) -> OidcProvider {
    let settings = json!({"issuer": fake.issuer, "client_id": CLIENT});
    OidcProvider::new(
        "corp",
        OidcSettings::parse(&settings, OidcFlavor::Generic).unwrap(),
        Some(Secret::new(SECRET.to_owned())),
        reqwest::Client::new(),
        Arc::new(SystemClock),
    )
}

#[tokio::test]
async fn oidc_signs_in_with_pkce_nonce_and_a_checked_id_token() {
    let fake = fake_provider().await;
    let idp = oidc(&fake);
    let run = |claims: Value| {
        let (fake, idp) = (Arc::clone(&fake), &idp);
        async move {
            let start = idp.start(&redirect()).await.unwrap();
            let to = &start.redirect_to;
            assert!(
                to.as_str()
                    .starts_with(&format!("{}/authorize?", fake.issuer))
            );
            assert_eq!(query(to, "code_challenge_method"), "S256");
            assert_eq!(query(to, "redirect_uri"), redirect().as_str());
            {
                let mut next = fake.next.lock().unwrap();
                next.challenge = query(to, "code_challenge");
                next.nonce = query(to, "nonce");
                next.claims = claims;
            }
            let state = query(to, "state");
            let cb = callback(&[("state", &state), ("code", CODE)]);
            idp.finish(&redirect(), &start.pending, &cb).await
        }
    };
    let who = run(json!({})).await.unwrap();
    assert_eq!(who.subject, "user-1");
    assert_eq!(who.email, "ada@example.test");
    assert!(who.email_verified);
    assert_eq!(who.groups, ["devs"]);

    // Each check refuses on its own.
    for (claims, check) in [
        (json!({"aud": "someone-else"}), "aud"),
        (json!({"iss": "https://evil.test"}), "iss"),
        (json!({"nonce": "replayed"}), "nonce"),
        (json!({"exp": now() - 3600}), "exp"),
    ] {
        let refused = run(claims).await.unwrap_err();
        assert_eq!(refused, IdentityError::InvalidResponse(check));
    }
    // A missing email comes from userinfo for the same subject.
    let who = run(json!({"email": null})).await.unwrap();
    assert_eq!(who.email, "ada@example.test");

    // The callback must carry the state of this sign-in, and a denial is a denial.
    let start = idp.start(&redirect()).await.unwrap();
    let wrong = callback(&[("state", "other"), ("code", CODE)]);
    let refused = idp.finish(&redirect(), &start.pending, &wrong).await;
    assert_eq!(
        refused.unwrap_err(),
        IdentityError::InvalidResponse("state")
    );
    let denied = callback(&[("error", "access_denied"), ("state", &start.pending.state)]);
    let refused = idp.finish(&redirect(), &start.pending, &denied).await;
    assert_eq!(refused.unwrap_err(), IdentityError::Denied);
    // A wrong code is refused by the token endpoint.
    let bad = callback(&[("state", &start.pending.state), ("code", "stale")]);
    let refused = idp.finish(&redirect(), &start.pending, &bad).await;
    assert_eq!(refused.unwrap_err(), IdentityError::InvalidResponse("code"));
}

#[tokio::test]
async fn github_signs_in_with_the_primary_verified_address_and_orgs() {
    let fake = fake_provider().await;
    let settings = json!({"client_id": CLIENT, "web_url": fake.issuer,
        "api_url": format!("{}/api", fake.issuer), "allowed_orgs": ["acme"]});
    let gh = GitHubProvider::new(
        "github",
        &settings,
        Some(Secret::new(SECRET.to_owned())),
        reqwest::Client::new(),
    )
    .unwrap();
    let start = gh.start(&redirect()).await.unwrap();
    assert!(query(&start.redirect_to, "scope").contains("read:org"));
    let cb = callback(&[("state", &start.pending.state), ("code", CODE)]);
    let who = gh.finish(&redirect(), &start.pending, &cb).await.unwrap();
    assert_eq!(who.subject, "42");
    assert_eq!(who.email, "ada@example.test");
    assert_eq!(who.display_name, "ada");
    assert_eq!(who.groups, ["acme"]);

    let other = json!({"client_id": CLIENT, "web_url": fake.issuer,
        "api_url": format!("{}/api", fake.issuer), "allowed_orgs": ["globex"]});
    let gh = GitHubProvider::new(
        "github",
        &other,
        Some(Secret::new(SECRET.into())),
        reqwest::Client::new(),
    )
    .unwrap();
    let start = gh.start(&redirect()).await.unwrap();
    let cb = callback(&[("state", &start.pending.state), ("code", CODE)]);
    let refused = gh.finish(&redirect(), &start.pending, &cb).await;
    assert_eq!(refused.unwrap_err(), IdentityError::Denied);
}

/// Starts a sign-in and programs the fake with its challenge, nonce and the claims to change;
/// returns the start and the state to send back.
async fn begin(
    fake: &Fake,
    idp: &OidcProvider,
    claims: Value,
) -> manthan_auth::identity::AuthorizationStart {
    let start = idp.start(&redirect()).await.unwrap();
    let to = &start.redirect_to;
    let mut next = fake.next.lock().unwrap();
    next.challenge = query(to, "code_challenge");
    next.nonce = query(to, "nonce");
    next.claims = claims;
    drop(next);
    start
}

#[tokio::test]
async fn apple_signs_in_with_a_form_post_and_the_name_of_the_first_sign_in() {
    let fake = fake_provider().await;
    let pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
            .unwrap();
    let team_key =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap();
    *fake.apple_key.lock().unwrap() = team_key.public_key().as_ref().to_vec();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(pkcs8.as_ref())
    );
    let apple = |pem: &str| {
        let settings = json!({"issuer": format!("{}/apple", fake.issuer), "client_id": CLIENT,
            "team_id": APPLE_TEAM, "key_id": APPLE_KEY_ID});
        OidcProvider::new(
            "apple",
            OidcSettings::parse(&settings, OidcFlavor::Apple).unwrap(),
            Some(Secret::new(pem.to_owned())),
            reqwest::Client::new(),
            Arc::new(SystemClock),
        )
    };
    let idp = apple(&pem);
    // Apple's ID token has no name, and says `email_verified` as a string.
    let apple_claims = json!({"iss": format!("{}/apple", fake.issuer), "name": null,
        "groups": null, "email": "ada@privaterelay.example.test", "email_verified": "true"});

    // The first sign-in: Apple posts the form with `user`, which holds the name.
    let start = begin(&fake, &idp, apple_claims.clone()).await;
    let to = &start.redirect_to;
    assert!(
        to.as_str()
            .starts_with(&format!("{}/apple/auth/authorize?", fake.issuer))
    );
    assert_eq!(query(to, "response_mode"), "form_post");
    assert_eq!(query(to, "scope"), "openid email name");
    let user = json!({"name": {"firstName": "Ada", "lastName": "Lovelace"},
        "email": "ada@privaterelay.example.test"})
    .to_string();
    let cb = callback(&[
        ("state", &start.pending.state),
        ("code", CODE),
        ("user", &user),
    ]);
    let who = idp.finish(&redirect(), &start.pending, &cb).await.unwrap();
    assert_eq!(who.subject, "user-1");
    assert_eq!(who.email, "ada@privaterelay.example.test");
    assert!(who.email_verified);
    assert_eq!(who.display_name, "Ada Lovelace");
    assert_eq!(who.groups.len(), 0);

    // Later sign-ins carry no `user`: the same person, without a name.
    let start = begin(&fake, &idp, apple_claims.clone()).await;
    let cb = callback(&[("state", &start.pending.state), ("code", CODE)]);
    let who = idp.finish(&redirect(), &start.pending, &cb).await.unwrap();
    assert_eq!(
        (who.subject.as_str(), who.display_name.as_str()),
        ("user-1", "")
    );

    // A client secret signed with another key is refused by Apple's token endpoint.
    let other =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
            .unwrap();
    let wrong = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(other.as_ref())
    );
    let idp = apple(&wrong);
    let start = begin(&fake, &idp, apple_claims).await;
    let cb = callback(&[("state", &start.pending.state), ("code", CODE)]);
    assert!(idp.finish(&redirect(), &start.pending, &cb).await.is_err());
}

fn microsoft(fake: &Fake, tenant: &str) -> OidcProvider {
    let settings = json!({"issuer": format!("{}/ms/{tenant}/v2.0", fake.issuer),
        "client_id": CLIENT});
    OidcProvider::new(
        "microsoft",
        OidcSettings::parse(&settings, OidcFlavor::Microsoft).unwrap(),
        Some(Secret::new(SECRET.to_owned())),
        reqwest::Client::new(),
        Arc::new(SystemClock),
    )
}

#[tokio::test]
async fn microsoft_checks_the_tenant_issuer_single_and_multi_tenant() {
    const TENANT: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
    const OTHER: &str = "72f988bf-86f1-41af-91ab-2d7cd011db47";
    let fake = fake_provider().await;
    let iss = |tenant: &str| format!("{}/ms/{tenant}/v2.0", fake.issuer);
    let run = |idp: OidcProvider, claims: Value| {
        let fake = Arc::clone(&fake);
        async move {
            let start = begin(&fake, &idp, claims).await;
            let cb = callback(&[("state", &start.pending.state), ("code", CODE)]);
            idp.finish(&redirect(), &start.pending, &cb).await
        }
    };

    // One tenant: the issuer is that tenant's, exactly.
    let ok = json!({"iss": iss(TENANT), "tid": TENANT});
    let who = run(microsoft(&fake, TENANT), ok).await.unwrap();
    assert_eq!(who.email, "ada@example.test");
    assert_eq!(who.display_name, "Ada");
    let other = json!({"iss": iss(OTHER), "tid": OTHER});
    let refused = run(microsoft(&fake, TENANT), other.clone()).await;
    assert_eq!(refused.unwrap_err(), IdentityError::InvalidResponse("iss"));

    // `common`: discovery's issuer is `.../{tenantid}/v2.0`; the token's tenant fills it in, and
    // the issuer must then name that same tenant.
    let who = run(microsoft(&fake, "common"), other).await.unwrap();
    assert_eq!(who.subject, "user-1");
    let who = run(
        microsoft(&fake, "common"),
        json!({"iss": iss(TENANT), "tid": TENANT}),
    )
    .await;
    assert!(who.is_ok());
    for claims in [
        json!({"iss": iss(OTHER), "tid": TENANT}),
        json!({"iss": iss(TENANT)}),
        json!({"iss": iss("{tenantid}")}),
        json!({"iss": iss("{tenantid}"), "tid": "{tenantid}"}),
    ] {
        let refused = run(microsoft(&fake, "common"), claims.clone()).await;
        assert_eq!(
            refused.unwrap_err(),
            IdentityError::InvalidResponse("iss"),
            "{claims}"
        );
    }
}

// --- a minimal LDAP server -----------------------------------------------------------------------

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(u8::try_from(len).unwrap());
    } else {
        let bytes = u32::try_from(len).unwrap().to_be_bytes();
        let skip = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | u8::try_from(4 - skip).unwrap());
        out.extend(&bytes[skip..]);
    }
    out.extend(content);
    out
}

fn octets(text: &str) -> Vec<u8> {
    tlv(0x04, text.as_bytes())
}

fn result(app_tag: u8, code: u8) -> Vec<u8> {
    let mut body = tlv(0x0a, &[code]);
    body.extend(octets(""));
    body.extend(octets(""));
    tlv(app_tag, &body)
}

/// One TLV: (tag, content, total length).
fn read_tlv(input: &[u8]) -> Option<(u8, &[u8], usize)> {
    let tag = *input.first()?;
    let first = *input.get(1)?;
    let (len, head) = if first < 0x80 {
        (usize::from(first), 2)
    } else {
        let n = usize::from(first & 0x7f);
        let mut len = 0usize;
        for b in input.get(2..2 + n)? {
            len = (len << 8) | usize::from(*b);
        }
        (len, 2 + n)
    };
    Some((tag, input.get(head..head + len)?, head + len))
}

async fn ldap_session(mut socket: TcpStream) {
    let mut buffer = Vec::new();
    loop {
        let mut chunk = [0u8; 4096];
        let Ok(n) = socket.read(&mut chunk).await else {
            return;
        };
        if n == 0 {
            return;
        }
        buffer.extend_from_slice(&chunk[..n]);
        while let Some((0x30, message, used)) = read_tlv(&buffer) {
            let message = message.to_vec();
            buffer.drain(..used);
            let (_, id, id_len) = read_tlv(&message).unwrap();
            let id = tlv(0x02, id);
            let (op, body, _) = read_tlv(&message[id_len..]).unwrap();
            let reply: Vec<Vec<u8>> = match op {
                // Bind: the service account, or ada with her password.
                0x60 => {
                    let (_, _version, used) = read_tlv(body).unwrap();
                    let (_, name, used2) = read_tlv(&body[used..]).unwrap();
                    let (_, password, _) = read_tlv(&body[used + used2..]).unwrap();
                    let ok = matches!(
                        (name, password),
                        (b"cn=svc,dc=example", b"svc-pw")
                            | (b"uid=ada,ou=people,dc=example", b"ada-pw")
                    );
                    vec![result(0x61, if ok { 0 } else { 49 })]
                }
                // Search: one entry when the filter names ada.
                0x63 => {
                    let wants_ada = body.windows(3).any(|w| w == b"ada");
                    let mut out = Vec::new();
                    if wants_ada {
                        let attr = |name: &str, value: &str| {
                            let mut a = octets(name);
                            a.extend(tlv(0x31, &octets(value)));
                            tlv(0x30, &a)
                        };
                        let mut attrs = attr("mail", "ada@example.test");
                        attrs.extend(attr("displayName", "Ada Lovelace"));
                        attrs.extend(attr("memberOf", "cn=devs,ou=groups,dc=example"));
                        attrs.extend(attr("entryUUID", "4f1c-ada"));
                        let mut entry = octets("uid=ada,ou=people,dc=example");
                        entry.extend(tlv(0x30, &attrs));
                        out.push(tlv(0x64, &entry));
                    }
                    out.push(result(0x65, 0));
                    out
                }
                // Unbind.
                0x42 => return,
                _ => vec![result(0x61, 2)],
            };
            for op in reply {
                let mut message = id.clone();
                message.extend(op);
                if socket.write_all(&tlv(0x30, &message)).await.is_err() {
                    return;
                }
            }
        }
    }
}

async fn fake_directory() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ldap://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(ldap_session(socket));
        }
    });
    url
}

#[tokio::test]
async fn ldap_binds_searches_and_binds_as_the_user() {
    let url = fake_directory().await;
    let settings = json!({"url": url, "starttls": false, "bind_dn": "cn=svc,dc=example",
        "search_base": "ou=people,dc=example"});
    let provider = LdapProvider::new(
        "dir",
        LdapSettings::parse(&settings).unwrap(),
        Some(Secret::new("svc-pw".to_owned())),
    );
    let who = provider
        .authenticate_password("ada", &Secret::new("ada-pw".to_owned()))
        .await
        .unwrap();
    assert_eq!(who.subject, "4f1c-ada");
    assert_eq!(who.email, "ada@example.test");
    assert_eq!(who.display_name, "Ada Lovelace");
    assert_eq!(who.groups, ["cn=devs,ou=groups,dc=example", "devs"]);

    let wrong = provider
        .authenticate_password("ada", &Secret::new("nope".to_owned()))
        .await;
    assert_eq!(wrong.unwrap_err(), IdentityError::InvalidCredentials);
    let unknown = provider
        .authenticate_password("bob", &Secret::new("ada-pw".to_owned()))
        .await;
    assert_eq!(unknown.unwrap_err(), IdentityError::InvalidCredentials);
    let empty = provider
        .authenticate_password("ada", &Secret::new(String::new()))
        .await;
    assert_eq!(empty.unwrap_err(), IdentityError::InvalidCredentials);

    let bad_service = LdapProvider::new(
        "dir",
        LdapSettings::parse(&settings).unwrap(),
        Some(Secret::new("wrong".to_owned())),
    );
    let refused = bad_service
        .authenticate_password("ada", &Secret::new("ada-pw".to_owned()))
        .await;
    assert!(matches!(refused, Err(IdentityError::Misconfigured(_))));
}
