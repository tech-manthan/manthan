//! The relying-party side of WebAuthn Level 3, as far as passkeys need it: the options the
//! browser gets, and the checks of what it sends back (client data, authenticator data, the COSE
//! public key, assertion signatures). Attestation is not requested (`"none"`), so its statement is
//! not checked: a passkey proves the same key signs again, not who made the authenticator.
//!
//! Signatures are checked with aws-lc-rs: ES256 (P-256), EdDSA (Ed25519) and RS256.

use aws_lc_rs::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// COSE algorithm ids we accept, most preferred first.
pub const ES256: i64 = -7;
/// Ed25519.
pub const EDDSA: i64 = -8;
/// RSASSA-PKCS1-v1_5 with SHA-256 (Windows Hello).
pub const RS256: i64 = -257;

/// How long the browser may take, in milliseconds.
const TIMEOUT_MS: u64 = 300_000;

const FLAG_UP: u8 = 0x01;
const FLAG_BE: u8 = 0x08;
const FLAG_AT: u8 = 0x40;

/// What failed. The names are safe to log and to answer with.
#[derive(thiserror::Error, Debug, Clone, Copy, PartialEq, Eq)]
#[error("passkey check failed: {0}")]
pub struct WebauthnError(pub &'static str);

type Result<T> = std::result::Result<T, WebauthnError>;

// --- CBOR ----------------------------------------------------------------------------------------

/// A CBOR value (RFC 8949), enough of it for attestation objects and COSE keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cbor {
    /// Major types 0 and 1.
    Int(i128),
    /// Major type 2.
    Bytes(Vec<u8>),
    /// Major type 3.
    Text(String),
    /// Major type 4.
    Array(Vec<Cbor>),
    /// Major type 5, in order.
    Map(Vec<(Cbor, Cbor)>),
    /// `false` / `true`.
    Bool(bool),
    /// `null` or `undefined`.
    Null,
}

impl Cbor {
    /// The value under an integer or text key of a map.
    #[must_use]
    pub fn get(&self, key: &Cbor) -> Option<&Cbor> {
        match self {
            Self::Map(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn int(&self) -> Option<i128> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b),
            _ => None,
        }
    }

    /// Encodes (canonical lengths), for tests and fakes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut Vec<u8>) {
        fn head(out: &mut Vec<u8>, major: u8, n: u64) {
            let m = major << 5;
            match n {
                0..=23 => out.push(m | u8::try_from(n).unwrap_or(0)),
                24..=0xff => out.extend([m | 24, u8::try_from(n).unwrap_or(0)]),
                0x100..=0xffff => {
                    out.push(m | 25);
                    out.extend(u16::try_from(n).unwrap_or(0).to_be_bytes());
                }
                0x1_0000..=0xffff_ffff => {
                    out.push(m | 26);
                    out.extend(u32::try_from(n).unwrap_or(0).to_be_bytes());
                }
                _ => {
                    out.push(m | 27);
                    out.extend(n.to_be_bytes());
                }
            }
        }
        let len = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        match self {
            Self::Int(n) if *n >= 0 => head(out, 0, u64::try_from(*n).unwrap_or(u64::MAX)),
            Self::Int(n) => head(out, 1, u64::try_from(-1 - *n).unwrap_or(u64::MAX)),
            Self::Bytes(b) => {
                head(out, 2, len(b.len()));
                out.extend(b);
            }
            Self::Text(t) => {
                head(out, 3, len(t.len()));
                out.extend(t.as_bytes());
            }
            Self::Array(items) => {
                head(out, 4, len(items.len()));
                for item in items {
                    item.write(out);
                }
            }
            Self::Map(pairs) => {
                head(out, 5, len(pairs.len()));
                for (k, v) in pairs {
                    k.write(out);
                    v.write(out);
                }
            }
            Self::Bool(false) => out.push(0xf4),
            Self::Bool(true) => out.push(0xf5),
            Self::Null => out.push(0xf6),
        }
    }
}

/// Decodes one value from the start of `input`; returns it and how many bytes it took.
pub fn cbor_decode(input: &[u8]) -> Result<(Cbor, usize)> {
    let mut pos = 0;
    let value = decode_at(input, &mut pos, 0)?;
    Ok((value, pos))
}

fn decode_at(input: &[u8], pos: &mut usize, depth: u32) -> Result<Cbor> {
    const BAD: WebauthnError = WebauthnError("cbor");
    if depth > 16 {
        return Err(BAD);
    }
    let first = *input.get(*pos).ok_or(BAD)?;
    *pos += 1;
    let (major, info) = (first >> 5, first & 0x1f);
    let mut take = |n: usize| -> Result<&[u8]> {
        let end = pos.checked_add(n).ok_or(BAD)?;
        let slice = input.get(*pos..end).ok_or(BAD)?;
        *pos = end;
        Ok(slice)
    };
    let arg: u64 = match info {
        0..=23 => u64::from(info),
        24 => u64::from(take(1)?[0]),
        25 => u64::from(u16::from_be_bytes(take(2)?.try_into().map_err(|_| BAD)?)),
        26 => u64::from(u32::from_be_bytes(take(4)?.try_into().map_err(|_| BAD)?)),
        27 => u64::from_be_bytes(take(8)?.try_into().map_err(|_| BAD)?),
        _ => return Err(BAD),
    };
    let size = |n: u64| {
        usize::try_from(n)
            .ok()
            .filter(|n| *n <= input.len())
            .ok_or(BAD)
    };
    Ok(match major {
        0 => Cbor::Int(i128::from(arg)),
        1 => Cbor::Int(-1 - i128::from(arg)),
        2 => Cbor::Bytes(take(size(arg)?)?.to_vec()),
        3 => Cbor::Text(String::from_utf8(take(size(arg)?)?.to_vec()).map_err(|_| BAD)?),
        4 => {
            let n = size(arg)?;
            let mut items = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                items.push(decode_at(input, pos, depth + 1)?);
            }
            Cbor::Array(items)
        }
        5 => {
            let n = size(arg)?;
            let mut pairs = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                let k = decode_at(input, pos, depth + 1)?;
                let v = decode_at(input, pos, depth + 1)?;
                pairs.push((k, v));
            }
            Cbor::Map(pairs)
        }
        7 => match info {
            20 => Cbor::Bool(false),
            21 => Cbor::Bool(true),
            22 | 23 => Cbor::Null,
            _ => return Err(BAD),
        },
        _ => return Err(BAD),
    })
}

// --- options -------------------------------------------------------------------------------------

/// Who the passkeys are for: the host of `public_url`, and its origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelyingParty {
    /// `rp.id`: the host of `public_url`.
    pub id: String,
    /// `rp.name`: the product name.
    pub name: String,
    /// `scheme://host[:port]` of `public_url`; the only origin accepted.
    pub origin: String,
}

impl RelyingParty {
    /// From `public_url`. `None` if it has no host.
    #[must_use]
    pub fn from_url(public_url: &url::Url, name: &str) -> Option<Self> {
        let host = public_url.host_str()?.to_owned();
        Some(Self {
            id: host,
            name: name.to_owned(),
            origin: public_url.origin().ascii_serialization(),
        })
    }
}

/// A credential to exclude or allow: its id and transports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownCredential {
    /// base64url.
    pub id: String,
    /// As the authenticator reported them.
    pub transports: Vec<String>,
}

fn descriptors(credentials: &[KnownCredential]) -> Value {
    Value::Array(
        credentials
            .iter()
            .map(|c| json!({"type": "public-key", "id": c.id, "transports": c.transports}))
            .collect(),
    )
}

/// `PublicKeyCredentialCreationOptions` as JSON (`PublicKeyCredential.parseCreationOptionsFromJSON`).
#[must_use]
pub fn creation_options(
    rp: &RelyingParty,
    challenge: &[u8],
    user_handle: &[u8],
    user_name: &str,
    display_name: &str,
    exclude: &[KnownCredential],
) -> Value {
    let params: Vec<Value> = [ES256, EDDSA, RS256]
        .iter()
        .map(|alg| json!({"type": "public-key", "alg": alg}))
        .collect();
    json!({
        "challenge": URL_SAFE_NO_PAD.encode(challenge),
        "rp": {"id": rp.id, "name": rp.name},
        "user": {
            "id": URL_SAFE_NO_PAD.encode(user_handle),
            "name": user_name,
            "displayName": if display_name.is_empty() { user_name } else { display_name },
        },
        "pubKeyCredParams": params,
        "timeout": TIMEOUT_MS,
        "attestation": "none",
        "authenticatorSelection": {"residentKey": "preferred", "userVerification": "preferred"},
        "excludeCredentials": descriptors(exclude),
    })
}

/// `PublicKeyCredentialRequestOptions` as JSON. An empty `allow` lets the browser offer
/// discoverable passkeys.
#[must_use]
pub fn request_options(rp: &RelyingParty, challenge: &[u8], allow: &[KnownCredential]) -> Value {
    json!({
        "challenge": URL_SAFE_NO_PAD.encode(challenge),
        "rpId": rp.id,
        "timeout": TIMEOUT_MS,
        "userVerification": "preferred",
        "allowCredentials": descriptors(allow),
    })
}

// --- responses -----------------------------------------------------------------------------------

fn b64(value: Option<&Value>, what: &'static str) -> Result<Vec<u8>> {
    let text = value.and_then(Value::as_str).ok_or(WebauthnError(what))?;
    URL_SAFE_NO_PAD
        .decode(text.trim_end_matches('='))
        .map_err(|_| WebauthnError(what))
}

fn check_client_data(raw: &[u8], kind: &str, challenge: &[u8], rp: &RelyingParty) -> Result<()> {
    let data: Value = serde_json::from_slice(raw).map_err(|_| WebauthnError("client_data"))?;
    if data["type"].as_str() != Some(kind) {
        return Err(WebauthnError("client_data_type"));
    }
    let sent = b64(data.get("challenge"), "challenge")?;
    if !crate::ct_eq(
        &URL_SAFE_NO_PAD.encode(sent),
        &URL_SAFE_NO_PAD.encode(challenge),
    ) {
        return Err(WebauthnError("challenge"));
    }
    if data["origin"].as_str() != Some(rp.origin.as_str()) {
        return Err(WebauthnError("origin"));
    }
    if data["crossOrigin"].as_bool() == Some(true) {
        return Err(WebauthnError("cross_origin"));
    }
    Ok(())
}

/// The fixed part of authenticator data.
struct AuthData<'a> {
    flags: u8,
    sign_count: u32,
    rest: &'a [u8],
}

fn parse_auth_data<'a>(raw: &'a [u8], rp: &RelyingParty) -> Result<AuthData<'a>> {
    if raw.len() < 37 {
        return Err(WebauthnError("authenticator_data"));
    }
    let rp_hash = Sha256::digest(rp.id.as_bytes());
    if raw[..32] != rp_hash[..] {
        return Err(WebauthnError("rp_id"));
    }
    let flags = raw[32];
    if flags & FLAG_UP == 0 {
        return Err(WebauthnError("user_presence"));
    }
    let sign_count = u32::from_be_bytes([raw[33], raw[34], raw[35], raw[36]]);
    Ok(AuthData {
        flags,
        sign_count,
        rest: &raw[37..],
    })
}

/// A passkey just registered, ready to store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCredential {
    /// base64url.
    pub credential_id: String,
    /// The COSE key, base64url.
    pub public_key: String,
    /// Initial counter.
    pub sign_count: u32,
    /// Hyphenated hex, or empty when the authenticator sent zeros.
    pub aaguid: String,
    /// From the response, if the browser gave them.
    pub transports: Vec<String>,
    /// Backup eligible (a synced passkey).
    pub backup_eligible: bool,
}

/// Checks a `navigator.credentials.create()` result (`PublicKeyCredential.toJSON()`).
pub fn verify_registration(
    credential: &Value,
    challenge: &[u8],
    rp: &RelyingParty,
) -> Result<NewCredential> {
    if credential["type"].as_str() != Some("public-key") {
        return Err(WebauthnError("type"));
    }
    let response = &credential["response"];
    let client_data = b64(response.get("clientDataJSON"), "client_data")?;
    check_client_data(&client_data, "webauthn.create", challenge, rp)?;
    let attestation = b64(response.get("attestationObject"), "attestation_object")?;
    let (object, _) = cbor_decode(&attestation)?;
    let auth_raw = object
        .get(&Cbor::Text("authData".into()))
        .and_then(Cbor::bytes)
        .ok_or(WebauthnError("authenticator_data"))?;
    let auth = parse_auth_data(auth_raw, rp)?;
    if auth.flags & FLAG_AT == 0 || auth.rest.len() < 18 {
        return Err(WebauthnError("attested_credential"));
    }
    let aaguid = &auth.rest[..16];
    let id_len = usize::from(u16::from_be_bytes([auth.rest[16], auth.rest[17]]));
    let id = auth
        .rest
        .get(18..18 + id_len)
        .ok_or(WebauthnError("credential_id"))?;
    let key_bytes = &auth.rest[18 + id_len..];
    let (key, used) = cbor_decode(key_bytes)?;
    let key_bytes = &key_bytes[..used];
    check_cose_key(&key)?;
    let raw_id = b64(credential.get("rawId").or(credential.get("id")), "raw_id")?;
    if raw_id != id {
        return Err(WebauthnError("credential_id"));
    }
    let transports = response["transports"]
        .as_array()
        .map(|t| {
            t.iter()
                .filter_map(Value::as_str)
                .filter(|t| t.len() <= 20)
                .take(8)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(NewCredential {
        credential_id: URL_SAFE_NO_PAD.encode(id),
        public_key: URL_SAFE_NO_PAD.encode(key_bytes),
        sign_count: auth.sign_count,
        aaguid: format_aaguid(aaguid),
        transports,
        backup_eligible: auth.flags & FLAG_BE != 0,
    })
}

fn format_aaguid(bytes: &[u8]) -> String {
    if bytes.iter().all(|b| *b == 0) {
        return String::new();
    }
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

const KTY: Cbor = Cbor::Int(1);
const ALG: Cbor = Cbor::Int(3);
const CRV: Cbor = Cbor::Int(-1);
const X: Cbor = Cbor::Int(-2);
const Y: Cbor = Cbor::Int(-3);

/// The key in the form aws-lc-rs verifies with.
enum PublicKey {
    P256(Vec<u8>),
    Ed25519(Vec<u8>),
    Rsa { n: Vec<u8>, e: Vec<u8> },
}

fn check_cose_key(key: &Cbor) -> Result<PublicKey> {
    let bad = WebauthnError("public_key");
    let alg = key.get(&ALG).and_then(Cbor::int).ok_or(bad)?;
    let kty = key.get(&KTY).and_then(Cbor::int).ok_or(bad)?;
    let bytes = |k: &Cbor| key.get(k).and_then(Cbor::bytes).map(<[u8]>::to_vec);
    match (i64::try_from(alg).map_err(|_| bad)?, kty) {
        (ES256, 2) => {
            let (x, y) = (bytes(&X).ok_or(bad)?, bytes(&Y).ok_or(bad)?);
            if key.get(&CRV).and_then(Cbor::int) != Some(1) || x.len() != 32 || y.len() != 32 {
                return Err(bad);
            }
            let mut point = vec![4];
            point.extend(x);
            point.extend(y);
            Ok(PublicKey::P256(point))
        }
        (EDDSA, 1) => {
            let x = bytes(&X).ok_or(bad)?;
            if key.get(&CRV).and_then(Cbor::int) != Some(6) || x.len() != 32 {
                return Err(bad);
            }
            Ok(PublicKey::Ed25519(x))
        }
        (RS256, 3) => {
            // For RSA keys, -1 is the modulus and -2 the exponent.
            let (n, e) = (bytes(&CRV).ok_or(bad)?, bytes(&X).ok_or(bad)?);
            if n.len() < 256 {
                return Err(bad);
            }
            Ok(PublicKey::Rsa { n, e })
        }
        _ => Err(WebauthnError("algorithm")),
    }
}

/// A stored passkey's key, for an assertion check.
#[derive(Clone, Debug)]
pub struct StoredCredential<'a> {
    /// base64url COSE key, as [`NewCredential::public_key`].
    pub public_key: &'a str,
    /// The counter stored last.
    pub sign_count: u32,
}

/// What a valid assertion says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assertion {
    /// The authenticator's counter now (the store refuses one that did not grow).
    pub sign_count: u32,
    /// `userHandle`, if the authenticator returned it (discoverable passkeys).
    pub user_handle: Option<Vec<u8>>,
}

/// The credential id (base64url) of a `navigator.credentials.get()` result, to look it up.
pub fn assertion_credential_id(credential: &Value) -> Result<String> {
    let raw = b64(credential.get("rawId").or(credential.get("id")), "raw_id")?;
    Ok(URL_SAFE_NO_PAD.encode(raw))
}

/// Checks a `navigator.credentials.get()` result against the stored key.
pub fn verify_assertion(
    credential: &Value,
    challenge: &[u8],
    rp: &RelyingParty,
    stored: &StoredCredential<'_>,
) -> Result<Assertion> {
    if credential["type"].as_str() != Some("public-key") {
        return Err(WebauthnError("type"));
    }
    let response = &credential["response"];
    let client_data = b64(response.get("clientDataJSON"), "client_data")?;
    check_client_data(&client_data, "webauthn.get", challenge, rp)?;
    let auth_raw = b64(response.get("authenticatorData"), "authenticator_data")?;
    let auth = parse_auth_data(&auth_raw, rp)?;
    let signature = b64(response.get("signature"), "signature")?;
    let key_bytes = URL_SAFE_NO_PAD
        .decode(stored.public_key)
        .map_err(|_| WebauthnError("public_key"))?;
    let key = check_cose_key(&cbor_decode(&key_bytes)?.0)?;
    let mut signed = auth_raw.clone();
    signed.extend(Sha256::digest(&client_data));
    let ok = match &key {
        PublicKey::P256(point) => UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, point)
            .verify(&signed, &signature)
            .is_ok(),
        PublicKey::Ed25519(x) => UnparsedPublicKey::new(&signature::ED25519, x)
            .verify(&signed, &signature)
            .is_ok(),
        PublicKey::Rsa { n, e } => RsaPublicKeyComponents { n, e }
            .verify(&signature::RSA_PKCS1_2048_8192_SHA256, &signed, &signature)
            .is_ok(),
    };
    if !ok {
        return Err(WebauthnError("signature"));
    }
    let counts = auth.sign_count != 0 || stored.sign_count != 0;
    if counts && auth.sign_count <= stored.sign_count {
        return Err(WebauthnError("sign_count"));
    }
    let user_handle = match response.get("userHandle") {
        Some(Value::String(s)) if !s.is_empty() => {
            Some(b64(Some(&Value::from(s.as_str())), "user_handle")?)
        }
        _ => None,
    };
    Ok(Assertion {
        sign_count: auth.sign_count,
        user_handle,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::SoftAuthenticator;

    fn rp() -> RelyingParty {
        RelyingParty::from_url(&"https://manthan.test".parse().unwrap(), "Manthan").unwrap()
    }

    #[test]
    fn cbor_round_trips_and_refuses_junk() {
        let value = Cbor::Map(vec![
            (Cbor::Int(1), Cbor::Int(2)),
            (Cbor::Int(-7), Cbor::Bytes(vec![0; 300])),
            (
                Cbor::Text("a".into()),
                Cbor::Array(vec![Cbor::Bool(true), Cbor::Null]),
            ),
            (Cbor::Int(70_000), Cbor::Int(-70_000)),
        ]);
        let bytes = value.encode();
        assert_eq!(cbor_decode(&bytes).unwrap(), (value, bytes.len()));
        for junk in [&[][..], &[0x5a, 0xff, 0xff, 0xff, 0xff], &[0x1f], &[0xbf]] {
            assert!(cbor_decode(junk).is_err());
        }
        let deep = [0x81_u8; 40];
        assert!(cbor_decode(&deep).is_err());
    }

    #[test]
    fn a_registered_passkey_signs_in_and_counts() {
        let rp = rp();
        let mut device = SoftAuthenticator::new(&rp.origin, &rp.id);
        let made = device.create(b"challenge-1", b"user-1");
        let new = verify_registration(&made, b"challenge-1", &rp).unwrap();
        assert_eq!(new.credential_id, device.credential_id());
        assert!(new.backup_eligible);
        assert_eq!(new.transports, ["internal", "hybrid"]);

        let got = device.get(b"challenge-2", Some(b"user-1"));
        let stored = StoredCredential {
            public_key: &new.public_key,
            sign_count: new.sign_count,
        };
        assert_eq!(assertion_credential_id(&got).unwrap(), new.credential_id);
        let ok = verify_assertion(&got, b"challenge-2", &rp, &stored).unwrap();
        assert_eq!(ok.user_handle.as_deref(), Some(&b"user-1"[..]));
        assert!(ok.sign_count > new.sign_count);

        // A replayed counter, another challenge, origin or relying party are refused.
        let again = StoredCredential {
            public_key: &new.public_key,
            sign_count: ok.sign_count,
        };
        assert_eq!(
            verify_assertion(&got, b"challenge-2", &rp, &again),
            Err(WebauthnError("sign_count"))
        );
        assert_eq!(
            verify_assertion(&got, b"other", &rp, &stored),
            Err(WebauthnError("challenge"))
        );
        let elsewhere = RelyingParty {
            origin: "https://evil.test".into(),
            ..rp.clone()
        };
        assert_eq!(
            verify_assertion(&got, b"challenge-2", &elsewhere, &stored),
            Err(WebauthnError("origin"))
        );
        let moved =
            RelyingParty::from_url(&"https://new.test".parse().unwrap(), "Manthan").unwrap();
        let mut other = SoftAuthenticator::new(&moved.origin, &moved.id);
        other.create(b"c", b"u");
        let foreign = other.get(b"challenge-2", None);
        assert_eq!(
            verify_assertion(&foreign, b"challenge-2", &rp, &stored),
            Err(WebauthnError("origin"))
        );
        // A signature by another key does not pass.
        let mut forged = got.clone();
        forged["response"]["signature"] = foreign["response"]["signature"].clone();
        assert_eq!(
            verify_assertion(&forged, b"challenge-2", &rp, &stored),
            Err(WebauthnError("signature"))
        );
    }

    #[test]
    fn registration_checks_the_ceremony() {
        let rp = rp();
        let mut device = SoftAuthenticator::new(&rp.origin, &rp.id);
        let made = device.create(b"challenge-1", b"user-1");
        assert_eq!(
            verify_registration(&made, b"other", &rp),
            Err(WebauthnError("challenge"))
        );
        let mut wrong_rp = SoftAuthenticator::new(&rp.origin, "other.test");
        let made = wrong_rp.create(b"challenge-1", b"user-1");
        assert_eq!(
            verify_registration(&made, b"challenge-1", &rp),
            Err(WebauthnError("rp_id"))
        );
        let options = creation_options(&rp, b"c", b"u", "ada@x.test", "", &[]);
        assert_eq!(options["rp"]["id"], "manthan.test");
        assert_eq!(options["user"]["displayName"], "ada@x.test");
        assert_eq!(options["pubKeyCredParams"][0]["alg"], ES256);
        let allow = [KnownCredential {
            id: "abc".into(),
            transports: vec!["usb".into()],
        }];
        let options = request_options(&rp, b"c", &allow);
        assert_eq!(options["allowCredentials"][0]["id"], "abc");
        assert_eq!(options["rpId"], "manthan.test");
    }
}
