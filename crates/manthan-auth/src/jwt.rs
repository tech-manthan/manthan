use std::collections::HashMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::pkcs8::spki::der::pem::LineEnding;
use ed25519_dalek::pkcs8::{DecodePrivateKey as _, DecodePublicKey as _, EncodePrivateKey as _};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use manthan_config::{JwtConfig, Secret};
use manthan_flags::{EvalContext, Flags, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{SessionId, UserId};
use manthan_protocol::manthan::Role;
use manthan_protocol::time::UnixMillis;
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use url::Url;
use uuid::Uuid;

use crate::{AccessClaims, AuthError, FamilyState, SessionRegistry, TokenService, UserAuth};

const KEY_FILE: &str = "jwt-ed25519.pem";
/// ADR-0007: whatever the flag says.
const MAX_TTL: Duration = Duration::from_mins(15);
/// Ours are about 500 bytes.
const MAX_JWT_LEN: usize = 4096;

/// Why auth could not be set up. Names files, never their contents.
#[derive(thiserror::Error, Debug)]
pub enum SetupError {
    /// A file or directory could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The cause.
        source: io::Error,
    },
    /// Not an Ed25519 key in PEM form.
    #[error("{0}: not an Ed25519 key (PKCS#8 PEM)")]
    BadKey(PathBuf),
    /// Argon2 parameters out of range.
    #[error("auth.password: {0}")]
    BadPasswordConfig(String),
    /// `[email]` cannot work. Never quotes the SMTP password.
    #[error("email: {0}")]
    BadEmailConfig(String),
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> SetupError {
    let path = path.to_owned();
    move |source| SetupError::Io { path, source }
}

/// Signs and checks EdDSA access tokens (ADR-0007). No other algorithm exists in this code, and a
/// `kid` is only ever looked up in the map of loaded keys.
pub struct JwtService {
    signing: SigningKey,
    kid: String,
    keys: HashMap<String, VerifyingKey>,
    issuer: String,
    audience: String,
    leeway: Duration,
    flags: Arc<dyn Flags>,
    sessions: Arc<SessionRegistry>,
}

impl std::fmt::Debug for JwtService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JwtService")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    alg: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    typ: Option<String>,
    kid: String,
    /// Extensions that a verifier must understand. We understand none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    crit: Option<serde_json::Value>,
}

#[derive(Serialize, Deserialize)]
struct Claims {
    iss: String,
    aud: String,
    sub: UserId,
    sid: SessionId,
    /// Informational: authorisation reads the database.
    role: Role,
    auth_time: i64,
    iat: i64,
    exp: i64,
    jti: String,
}

impl JwtService {
    /// The id of the signing key (as in the JWKS), for comparing replicas.
    #[must_use]
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// Loads `cfg.key_file` and the previous keys. Without a configured file it uses
    /// `{data_dir}/jwt-ed25519.pem` and creates it (mode 0600) when it is missing. `public_url`
    /// becomes `iss`.
    pub fn new(
        cfg: &JwtConfig,
        data_dir: &Path,
        public_url: &Url,
        flags: Arc<dyn Flags>,
        sessions: Arc<SessionRegistry>,
    ) -> Result<Self, SetupError> {
        let signing = match &cfg.key_file {
            Some(path) => load_signing_key(path)?,
            None => load_or_generate(data_dir)?,
        };
        let kid = key_id(&signing.verifying_key());
        let mut keys = HashMap::new();
        for path in &cfg.previous_key_files {
            let key = load_verifying_key(path)?;
            keys.insert(key_id(&key), key);
        }
        keys.insert(kid.clone(), signing.verifying_key());
        Ok(Self {
            signing,
            kid,
            keys,
            issuer: public_url.as_str().trim_end_matches('/').to_owned(),
            audience: cfg.audience.clone(),
            leeway: cfg.leeway,
            flags,
            sessions,
        })
    }

    fn sign(&self, claims: &Claims) -> Result<String, serde_json::Error> {
        let header = Header {
            alg: "EdDSA".to_owned(),
            typ: Some("JWT".to_owned()),
            kid: self.kid.clone(),
            crit: None,
        };
        let mut jwt = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?);
        jwt.push('.');
        jwt.push_str(&URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims)?));
        let signature = self.signing.sign(jwt.as_bytes());
        jwt.push('.');
        jwt.push_str(&URL_SAFE_NO_PAD.encode(signature.to_bytes()));
        Ok(jwt)
    }

    /// The claims, if the signature, issuer and audience are right. Does not look at the time.
    fn decode(&self, jwt: &str) -> Option<Claims> {
        if jwt.len() > MAX_JWT_LEN {
            return None;
        }
        let (signed, signature) = jwt.rsplit_once('.')?;
        let (header, payload) = signed.split_once('.')?;
        let header: Header = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
        if header.alg != "EdDSA" || header.crit.is_some() {
            return None;
        }
        let key = self.keys.get(&header.kid)?;
        let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(signature).ok()?).ok()?;
        key.verify_strict(signed.as_bytes(), &signature).ok()?;
        let claims: Claims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
        (claims.iss == self.issuer && claims.aud == self.audience).then_some(claims)
    }
}

impl TokenService for JwtService {
    fn issue_access(
        &self,
        user: &UserAuth,
        session_family: Uuid,
        auth_time: UnixMillis,
        now: UnixMillis,
    ) -> Result<(Secret<String>, UnixMillis), AuthError> {
        let ttl = self.flags.auth_session_access_ttl(&EvalContext::default());
        let exp = now.saturating_add(ttl.min(MAX_TTL)).as_secs();
        let claims = Claims {
            iss: self.issuer.clone(),
            aud: self.audience.clone(),
            sub: UserId::from_uuid(user.id),
            sid: SessionId::from_uuid(session_family),
            role: user.role,
            auth_time: auth_time.as_secs(),
            iat: now.as_secs(),
            exp,
            jti: Uuid::now_v7().to_string(),
        };
        let jwt = self.sign(&claims).map_err(|error| {
            tracing::error!(%error, "could not encode an access token");
            ErrorCode::InternalError
        })?;
        Ok((Secret::new(jwt), from_secs(exp)))
    }

    fn verify_access(&self, jwt: &str, now: UnixMillis) -> Result<AccessClaims, AuthError> {
        let claims = self.decode(jwt).ok_or(ErrorCode::InvalidAccessToken)?;
        if now >= from_secs(claims.exp).saturating_add(self.leeway) {
            return Err(ErrorCode::AccessTokenExpired.into());
        }
        let session_family = claims.sid.uuid();
        if self.sessions.state(session_family) == FamilyState::Revoked {
            return Err(ErrorCode::InvalidAccessToken.into());
        }
        Ok(AccessClaims {
            user_id: claims.sub.uuid(),
            session_family,
            auth_time: from_secs(claims.auth_time),
            expires_at: from_secs(claims.exp),
            jti: claims.jti,
        })
    }
}

fn from_secs(secs: i64) -> UnixMillis {
    UnixMillis(secs.saturating_mul(1000))
}

/// Derived from the public key, so it needs no bookkeeping.
fn key_id(key: &VerifyingKey) -> String {
    URL_SAFE_NO_PAD.encode(&Sha256::digest(key.as_bytes())[..12])
}

fn read(path: &Path) -> Result<String, SetupError> {
    let access = manthan_os::fs::access(path).map_err(io_error(path))?;
    if !access.private {
        tracing::warn!(
            path = %path.display(),
            access = %access.detail,
            fix = %manthan_os::fs::fix_command(path, false),
            "the signing key is readable by other users",
        );
    }
    fs::read_to_string(path).map_err(io_error(path))
}

fn load_signing_key(path: &Path) -> Result<SigningKey, SetupError> {
    SigningKey::from_pkcs8_pem(&read(path)?).map_err(|_| SetupError::BadKey(path.to_owned()))
}

/// An old key file holds the private key; a public key alone is enough.
fn load_verifying_key(path: &Path) -> Result<VerifyingKey, SetupError> {
    let pem = read(path)?;
    SigningKey::from_pkcs8_pem(&pem)
        .map(|k| k.verifying_key())
        .or_else(|_| VerifyingKey::from_public_key_pem(&pem))
        .map_err(|_| SetupError::BadKey(path.to_owned()))
}

fn load_or_generate(data_dir: &Path) -> Result<SigningKey, SetupError> {
    let path = data_dir.join(KEY_FILE);
    if !path.exists() {
        generate(data_dir, &path)?;
    }
    load_signing_key(&path)
}

/// Writes a complete file first and then links it into place, so a crash never leaves half a key
/// and two starting processes end up with the same one.
fn generate(data_dir: &Path, path: &Path) -> Result<(), SetupError> {
    manthan_os::fs::create_private_dir_all(data_dir).map_err(io_error(data_dir))?;
    let mut seed = [0_u8; 32];
    rand::rng().fill_bytes(&mut seed);
    let pem = SigningKey::from_bytes(&seed)
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|_| SetupError::BadKey(path.to_owned()))?;

    let temp = data_dir.join(format!(".{KEY_FILE}.{}", Uuid::now_v7()));
    let mut options = fs::OpenOptions::new();
    let written = manthan_os::fs::open_private(options.write(true).create_new(true), &temp)
        .and_then(|mut file| {
            file.write_all(pem.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| match fs::hard_link(&temp, path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            other => other,
        });
    let _ = fs::remove_file(&temp);
    written.map_err(io_error(path))?;
    tracing::info!(path = %path.display(), "generated a new access-token signing key");
    Ok(())
}

#[cfg(test)]
mod tests {
    use manthan_flags::testing::StaticFlags;
    use serde_json::json;

    use super::*;
    use crate::testing::user;

    const NOW: UnixMillis = UnixMillis(1_797_638_400_000);
    const URL: &str = "https://manthan.test";

    fn service(dir: &Path, url: &str, cfg: &JwtConfig) -> JwtService {
        let flags = Arc::new(StaticFlags::new());
        let url = Url::parse(url).unwrap();
        JwtService::new(cfg, dir, &url, flags, Arc::default()).unwrap()
    }

    fn issue(service: &JwtService) -> (String, UserAuth, Uuid) {
        let (user, family) = (user(Role::Member), Uuid::now_v7());
        let issued = service.issue_access(&user, family, UnixMillis(5000), NOW);
        (issued.unwrap().0.into_inner(), user, family)
    }

    fn code(service: &JwtService, jwt: &str) -> ErrorCode {
        service.verify_access(jwt, NOW).unwrap_err().code
    }

    fn encode(value: &serde_json::Value) -> String {
        URL_SAFE_NO_PAD.encode(value.to_string())
    }

    /// `jwt` with another header, signed by the service's own key.
    fn resigned(service: &JwtService, jwt: &str, header: &serde_json::Value) -> String {
        let payload = jwt.split('.').nth(1).unwrap();
        let signed = format!("{}.{payload}", encode(header));
        let signature = service.signing.sign(signed.as_bytes()).to_bytes();
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
    }

    #[test]
    fn tokens_round_trip_with_the_documented_claims() {
        let dir = tempfile::tempdir().unwrap();
        let service = service(dir.path(), URL, &JwtConfig::default());
        let (jwt, user, family) = issue(&service);
        let claims = service.verify_access(&jwt, NOW).unwrap();
        assert_eq!((claims.user_id, claims.session_family), (user.id, family));
        assert_eq!(claims.auth_time, UnixMillis(5000));
        assert_eq!(claims.expires_at, NOW.saturating_add(MAX_TTL));
        let payload = URL_SAFE_NO_PAD.decode(jwt.split('.').nth(1).unwrap());
        let payload: serde_json::Value = serde_json::from_slice(&payload.unwrap()).unwrap();
        let mut names: Vec<_> = payload.as_object().unwrap().keys().cloned().collect();
        names.sort_unstable();
        let expected = [
            "aud",
            "auth_time",
            "exp",
            "iat",
            "iss",
            "jti",
            "role",
            "sid",
            "sub",
        ];
        assert_eq!(names, expected);
        assert_eq!(payload["iss"], "https://manthan.test");
        service.sessions.revoke(family, NOW);
        assert_eq!(code(&service, &jwt), ErrorCode::InvalidAccessToken);
    }

    /// T-SESS-02.
    #[test]
    fn jwt_rejects_alg_none_and_hs256() {
        let dir = tempfile::tempdir().unwrap();
        let service = service(dir.path(), URL, &JwtConfig::default());
        let (jwt, ..) = issue(&service);
        let payload = jwt.split('.').nth(1).unwrap();
        for alg in ["none", "None", "HS256", "eddsa", "ES256"] {
            let header = json!({"alg": alg, "typ": "JWT", "kid": service.kid});
            let unsigned = format!("{}.{payload}.", encode(&header));
            assert_eq!(code(&service, &unsigned), ErrorCode::InvalidAccessToken);
            let signed = resigned(&service, &jwt, &header);
            assert_eq!(code(&service, &signed), ErrorCode::InvalidAccessToken);
            // HMAC-SHA256 keyed with the public key bytes: the classic confusion attack.
            let text = format!("{}.{payload}", encode(&header));
            let mac = hmac_sha256(service.signing.verifying_key().as_bytes(), text.as_bytes());
            let forged = format!("{text}.{}", URL_SAFE_NO_PAD.encode(mac));
            assert_eq!(code(&service, &forged), ErrorCode::InvalidAccessToken);
        }
        let crit = json!({"alg": "EdDSA", "kid": service.kid, "crit": ["b64"]});
        let jwt = resigned(&service, &jwt, &crit);
        assert_eq!(code(&service, &jwt), ErrorCode::InvalidAccessToken);
    }

    fn hmac_sha256(key: &[u8; 32], text: &[u8]) -> Vec<u8> {
        let pad = |x: u8| {
            let mut block = [x; 64];
            block.iter_mut().zip(key).for_each(|(b, k)| *b ^= k);
            block
        };
        let inner = Sha256::new().chain_update(pad(0x36)).chain_update(text);
        let outer = Sha256::new().chain_update(pad(0x5c));
        outer.chain_update(inner.finalize()).finalize().to_vec()
    }

    /// T-SESS-02.
    #[test]
    fn jwt_rejects_wrong_iss_or_aud() {
        let dir = tempfile::tempdir().unwrap();
        let service = |url, audience: &str| {
            let cfg = JwtConfig {
                audience: audience.to_owned(),
                ..JwtConfig::default()
            };
            service(dir.path(), url, &cfg)
        };
        let ours = service(URL, "manthan");
        for other in [
            service("https://evil.test", "manthan"),
            service(URL, "other"),
        ] {
            let (jwt, ..) = issue(&other);
            assert!(other.verify_access(&jwt, NOW).is_ok());
            assert_eq!(code(&ours, &jwt), ErrorCode::InvalidAccessToken);
        }
    }

    /// T-SESS-02. The path does exist; nothing is read because `kid` is only a map key.
    #[test]
    fn jwt_rejects_unknown_kid() {
        let dir = tempfile::tempdir().unwrap();
        let service = service(dir.path(), URL, &JwtConfig::default());
        let (jwt, ..) = issue(&service);
        let key_path = dir.path().join(KEY_FILE);
        for kid in ["../../etc/passwd", "", key_path.to_str().unwrap()] {
            let header = json!({"alg": "EdDSA", "kid": kid});
            let jwt = resigned(&service, &jwt, &header);
            assert_eq!(code(&service, &jwt), ErrorCode::InvalidAccessToken);
        }
    }

    /// T-SESS-02.
    #[test]
    fn jwt_expired_returns_access_token_expired() {
        let dir = tempfile::tempdir().unwrap();
        let service = service(dir.path(), URL, &JwtConfig::default());
        let (jwt, ..) = issue(&service);
        let end = NOW.saturating_add(MAX_TTL + Duration::from_secs(30));
        assert!(service.verify_access(&jwt, UnixMillis(end.0 - 1)).is_ok());
        let late = service.verify_access(&jwt, end).unwrap_err();
        assert_eq!(late.code, ErrorCode::AccessTokenExpired);
        // An expired forgery is still a forgery.
        let tampered = format!("{}x", &jwt[..jwt.len() - 1]);
        let late = service.verify_access(&tampered, end).unwrap_err();
        assert_eq!(late.code, ErrorCode::InvalidAccessToken);
    }

    /// T-SESS-02.
    #[test]
    fn jwt_previous_key_still_verifies_during_rotation() {
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (jwt, ..) = issue(&service(old.path(), URL, &JwtConfig::default()));
        let removed = service(new.path(), URL, &JwtConfig::default());
        assert_eq!(code(&removed, &jwt), ErrorCode::InvalidAccessToken);
        let cfg = JwtConfig {
            previous_key_files: vec![old.path().join(KEY_FILE)],
            ..JwtConfig::default()
        };
        let rotated = service(new.path(), URL, &cfg);
        assert!(rotated.verify_access(&jwt, NOW).is_ok());
        assert_eq!(rotated.kid, removed.kid);
    }

    #[test]
    fn key_file_is_private_kept_and_checked() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        let first = service(&dir, URL, &JwtConfig::default());
        assert!(
            manthan_os::fs::is_private(&dir.join(KEY_FILE)).unwrap(),
            "{:?}",
            manthan_os::fs::access(&dir.join(KEY_FILE))
        );
        assert!(
            manthan_os::fs::is_private(&dir).unwrap(),
            "{:?}",
            manthan_os::fs::access(&dir)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir.join(KEY_FILE)), 0o600);
            assert_eq!(mode(&dir), 0o700);
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(service(&dir, URL, &JwtConfig::default()).kid, first.kid);

        // A configured file is never invented, and junk is refused without being quoted.
        let path = root.path().join("configured.pem");
        let cfg = JwtConfig {
            key_file: Some(path.clone()),
            ..JwtConfig::default()
        };
        let load = || {
            let url = Url::parse(URL).unwrap();
            let flags = Arc::new(StaticFlags::new());
            JwtService::new(&cfg, &dir, &url, flags, Arc::default())
        };
        assert!(matches!(load(), Err(SetupError::Io { .. })));
        fs::write(&path, "SENTINEL").unwrap();
        let error = load().unwrap_err();
        assert!(matches!(error, SetupError::BadKey(_)));
        assert!(!format!("{error} {error:?} {first:?}").contains("SENTINEL"));
    }
}
