//! Prefixed public IDs (ADR-0006, `docs/specs/db-schema.md` § Public ids).
//!
//! A public ID is `<prefix>_` + the row's UUIDv7 as 26 lowercase Crockford base32 characters
//! (TypeID encoding). Each kind of ID is its own type, so a `key_` ID cannot be passed where a
//! `usr_` ID is expected.

use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

use uuid::Uuid;

/// Crockford base32 alphabet, lowercase (TypeID).
const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
/// Length of the encoded UUID part.
const ENCODED_LEN: usize = 26;

/// A kind of public ID: fixes the prefix.
pub trait IdKind {
    /// Prefix without the trailing underscore, e.g. `"usr"`.
    const PREFIX: &'static str;

    /// Name of the type in a JSON Schema (`ThreadId`); empty: `Id_<prefix>`.
    #[cfg(feature = "schema")]
    const SCHEMA_NAME: &'static str = "";
}

/// A typed public ID wrapping a row UUID.
pub struct PublicId<K: IdKind> {
    uuid: Uuid,
    kind: PhantomData<fn() -> K>,
}

impl<K: IdKind> PublicId<K> {
    /// Wraps an existing UUID (from a database row).
    #[must_use]
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self {
            uuid,
            kind: PhantomData,
        }
    }

    /// Creates a new ID from a fresh UUIDv7 (current time).
    #[must_use]
    pub fn new_v7() -> Self {
        Self::from_uuid(Uuid::now_v7())
    }

    /// The row UUID (stored as canonical hyphenated text in the database).
    #[must_use]
    pub const fn uuid(&self) -> Uuid {
        self.uuid
    }

    /// The prefix of this ID kind, without underscore.
    #[must_use]
    pub const fn prefix() -> &'static str {
        K::PREFIX
    }
}

/// A string `<prefix>_<26 base32 characters>`.
#[cfg(feature = "openapi")]
impl<K: IdKind> utoipa::PartialSchema for PublicId<K> {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        utoipa::openapi::ObjectBuilder::new()
            .schema_type(utoipa::openapi::schema::Type::String)
            .pattern(Some(format!(
                "^{}_[0-9a-hjkmnp-tv-z]{{{ENCODED_LEN}}}$",
                K::PREFIX
            )))
            .description(Some(format!("Public id with prefix `{}_`", K::PREFIX)))
            .into()
    }
}

#[cfg(feature = "openapi")]
impl<K: IdKind> utoipa::ToSchema for PublicId<K> {
    fn name() -> std::borrow::Cow<'static, str> {
        format!("Id_{}", K::PREFIX).into()
    }
}

/// A string `<prefix>_<26 base32 characters>`.
#[cfg(feature = "schema")]
impl<K: IdKind> schemars::JsonSchema for PublicId<K> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        if K::SCHEMA_NAME.is_empty() {
            format!("Id_{}", K::PREFIX).into()
        } else {
            K::SCHEMA_NAME.into()
        }
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": format!("^{}_[0-9a-hjkmnp-tv-z]{{{ENCODED_LEN}}}$", K::PREFIX),
            "description": format!("Public id with prefix `{}_`.", K::PREFIX),
        })
    }
}

// Manual impls: derives would add `K: Trait` bounds.
impl<K: IdKind> Clone for PublicId<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K: IdKind> Copy for PublicId<K> {}
impl<K: IdKind> PartialEq for PublicId<K> {
    fn eq(&self, other: &Self) -> bool {
        self.uuid == other.uuid
    }
}
impl<K: IdKind> Eq for PublicId<K> {}
impl<K: IdKind> PartialOrd for PublicId<K> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<K: IdKind> Ord for PublicId<K> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.uuid.cmp(&other.uuid)
    }
}
impl<K: IdKind> std::hash::Hash for PublicId<K> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.uuid.hash(state);
    }
}

impl<K: IdKind> fmt::Display for PublicId<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}_{}", K::PREFIX, encode_uuid(self.uuid))
    }
}

impl<K: IdKind> fmt::Debug for PublicId<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Why a public ID failed to parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdParseError {
    /// The prefix is missing or is not the expected one.
    #[error("expected an id starting with `{expected}_`")]
    WrongPrefix {
        /// The prefix this type requires.
        expected: &'static str,
    },
    /// The part after the prefix is not 26 valid lowercase Crockford base32 characters, or is not a
    /// UUIDv7.
    #[error("malformed id")]
    Malformed,
}

impl<K: IdKind> FromStr for PublicId<K> {
    type Err = IdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let rest = s
            .strip_prefix(K::PREFIX)
            .and_then(|r| r.strip_prefix('_'))
            .ok_or(IdParseError::WrongPrefix {
                expected: K::PREFIX,
            })?;
        decode_uuid(rest)
            // Every id Manthan issues is a UUIDv7: refuse nil, max and other versions.
            .filter(|u| u.get_version_num() == 7 && u.get_variant() == uuid::Variant::RFC4122)
            .map(Self::from_uuid)
            .ok_or(IdParseError::Malformed)
    }
}

impl<K: IdKind> serde::Serialize for PublicId<K> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de, K: IdKind> serde::Deserialize<'de> for PublicId<K> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Encodes a UUID as 26 lowercase Crockford base32 characters (TypeID).
#[must_use]
pub fn encode_uuid(uuid: Uuid) -> String {
    let value = uuid.as_u128();
    (0..ENCODED_LEN)
        .map(|i| {
            let shift = 5 * (ENCODED_LEN - 1 - i);
            // Masked to 5 bits, so the cast cannot truncate.
            #[allow(clippy::cast_possible_truncation)]
            let index = ((value >> shift) & 0x1f) as usize;
            char::from(ALPHABET[index])
        })
        .collect()
}

/// Decodes 26 lowercase Crockford base32 characters into a UUID. `None` if malformed.
#[must_use]
pub fn decode_uuid(s: &str) -> Option<Uuid> {
    let bytes = s.as_bytes();
    if bytes.len() != ENCODED_LEN || bytes[0] > b'7' {
        return None;
    }
    let mut value: u128 = 0;
    for &b in bytes {
        let digit = ALPHABET.iter().position(|&a| a == b)?;
        value = (value << 5) | digit as u128;
    }
    Some(Uuid::from_u128(value))
}

macro_rules! id_kinds {
    ($( $(#[$meta:meta])* $kind:ident, $alias:ident, $prefix:literal; )+) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            pub enum $kind {}
            impl IdKind for $kind {
                const PREFIX: &'static str = $prefix;
            }
            #[doc = concat!("Public ID with prefix `", $prefix, "_`.")]
            pub type $alias = PublicId<$kind>;
        )+
    };
}

id_kinds! {
    /// Marker: user (`usr_`).
    UserKind, UserId, "usr";
    /// Marker: API key record (`key_`).
    ApiKeyKind, ApiKeyId, "key";
    /// Marker: invite (`inv_`).
    InviteKind, InviteId, "inv";
    /// Marker: model registry entry (`mdl_`).
    ModelKind, ModelId, "mdl";
    /// Marker: session family (`ses_`).
    SessionKind, SessionId, "ses";
    /// Marker: plan (`pln_`).
    PlanKind, PlanId, "pln";
    /// Marker: waitlist entry (`wl_`).
    WaitlistKind, WaitlistId, "wl";
    /// Marker: audit-log entry (`aud_`).
    AuditKind, AuditId, "aud";
    /// Marker: device-code grant (`dev_`).
    DeviceKind, DeviceId, "dev";
    /// Marker: request ID (`req_`).
    RequestKind, RequestId, "req";
    /// Marker: flag targeting rule (`rul_`).
    RuleKind, RuleId, "rul";
    /// Marker: usage event (`use_`).
    UsageKind, UsageEventId, "use";
    /// Marker: catalog download job (`dl_`).
    DownloadKind, DownloadId, "dl";
    /// Marker: organisation (`org_`).
    OrgKind, OrgId, "org";
    /// Marker: team (`team_`).
    TeamKind, TeamId, "team";
    /// Marker: SCIM token (`sct_`).
    ScimTokenKind, ScimTokenId, "sct";
    /// Marker: identity provider (`idp_`).
    IdpKind, IdpId, "idp";
    /// Marker: linked external identity (`idn_`).
    IdentityKind, IdentityId, "idn";
    /// Marker: passkey (`pky_`).
    PasskeyKind, PasskeyId, "pky";
    /// Marker: sign-in challenge (email link or code, second step, passkey ceremony, SSO round trip) (`chl_`).
    ChallengeKind, ChallengeId, "chl";
    /// Marker: project (`prj_`).
    ProjectKind, ProjectId, "prj";
    /// Marker: conversation (`cnv_`).
    ConversationKind, ConversationId, "cnv";
    /// Marker: message (`msg_`).
    MessageKind, MessageId, "msg";
    /// Marker: artifact version (`art_`).
    ArtifactKind, ArtifactId, "art";
    /// Marker: uploaded file (`file_`).
    FileKind, FileId, "file";
    /// Marker: share link (`shr_`).
    ShareKind, ShareId, "shr";
    /// Marker: memory item (`mem_`).
    MemoryKind, MemoryId, "mem";
    /// Marker: stored response (`resp_`).
    ResponseKind, ResponseId, "resp";
    /// Marker: inference worker (`wrk_`).
    WorkerKind, WorkerId, "wrk";
    /// Marker: abuse report (`rpt_`).
    ReportKind, ReportId, "rpt";
    /// Marker: MCP connector (`con_`).
    ConnectorKind, ConnectorId, "con";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_checks_prefix() {
        let id = UserId::new_v7();
        let text = id.to_string();
        assert!(text.starts_with("usr_"));
        assert_eq!(text.len(), 4 + ENCODED_LEN);
        assert_eq!(text.parse::<UserId>().unwrap(), id);
        assert_eq!(
            text.parse::<ApiKeyId>().unwrap_err(),
            IdParseError::WrongPrefix { expected: "key" }
        );
    }

    #[test]
    fn known_vector() {
        // TypeID spec vector: 00000000-0000-0000-0000-000000000001 → 00000000000000000000000001
        let uuid = Uuid::from_u128(1);
        assert_eq!(encode_uuid(uuid), "00000000000000000000000001");
        // Max UUID encodes to 7zzz… (first char carries 3 bits).
        assert_eq!(encode_uuid(Uuid::max()), "7zzzzzzzzzzzzzzzzzzzzzzzzz");
        assert_eq!(decode_uuid("7zzzzzzzzzzzzzzzzzzzzzzzzz"), Some(Uuid::max()));
    }

    #[test]
    fn rejects_malformed() {
        assert_eq!(decode_uuid("8zzzzzzzzzzzzzzzzzzzzzzzzz"), None);
        assert_eq!(decode_uuid("0000000000000000000000000u"), None); // 'u' not in alphabet
        assert_eq!(decode_uuid("0000000000000000000000000A"), None); // uppercase rejected
        assert_eq!(decode_uuid("short"), None);
        assert!("usr_".parse::<UserId>().is_err());
    }

    #[test]
    fn serde_as_string() {
        let id = ModelId::from_uuid(Uuid::from_u128(0x01a2_8b99_2800_7000_8000_0000_0000_002a));
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"mdl_01ma5sja00e00800000000001a\"");
        let back: ModelId = serde_json::from_str(&json).unwrap();
        assert_eq!(back, id);
    }
}
