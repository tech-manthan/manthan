//! SCIM 2.0 (RFC 7643, RFC 7644) bodies for `/scim/v2/*`: users become org members, groups
//! become teams (`docs/specs/server-v1.md` § SCIM). Field names are SCIM's camelCase. Errors on
//! these routes use [`ScimError`], not the usual error body.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `urn:ietf:params:scim:schemas:core:2.0:User`.
pub const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
/// `urn:ietf:params:scim:schemas:core:2.0:Group`.
pub const GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
/// `urn:ietf:params:scim:api:messages:2.0:ListResponse`.
pub const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
/// `urn:ietf:params:scim:api:messages:2.0:PatchOp`.
pub const PATCH_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";
/// `urn:ietf:params:scim:api:messages:2.0:Error`.
pub const ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";

/// Resource metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScimMeta {
    /// `User` or `Group`.
    pub resource_type: String,
    /// RFC 3339.
    #[serde(default)]
    pub created: Option<String>,
    /// RFC 3339.
    #[serde(default)]
    pub last_modified: Option<String>,
    /// Path of the resource, relative to `public_url`.
    #[serde(default)]
    pub location: Option<String>,
}

/// A user's name parts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScimName {
    /// Whole name.
    #[serde(default)]
    pub formatted: Option<String>,
    /// Given name.
    #[serde(default)]
    pub given_name: Option<String>,
    /// Family name.
    #[serde(default)]
    pub family_name: Option<String>,
}

/// An email of a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScimEmail {
    /// Address.
    pub value: String,
    /// The one Manthan uses.
    #[serde(default)]
    pub primary: bool,
    /// `work`, ...
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

/// A SCIM user. `id` is the Manthan user id; `active: false` removes the org membership and
/// signs the person out of the org, but keeps the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScimUser {
    /// Schemas.
    pub schemas: Vec<String>,
    /// Set by the server.
    #[serde(default)]
    pub id: Option<String>,
    /// The directory's id.
    #[serde(default)]
    pub external_id: Option<String>,
    /// Usually the email.
    pub user_name: String,
    /// Name parts.
    #[serde(default)]
    pub name: Option<ScimName>,
    /// Display name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Emails.
    #[serde(default)]
    pub emails: Vec<ScimEmail>,
    /// Member of the org.
    #[serde(default = "yes")]
    pub active: bool,
    /// Set by the server.
    #[serde(default)]
    pub meta: Option<ScimMeta>,
}

const fn yes() -> bool {
    true
}

/// A member reference of a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScimMemberRef {
    /// User id.
    pub value: String,
    /// Display name.
    #[serde(default)]
    pub display: Option<String>,
}

/// A SCIM group, mapped to a team of the org.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScimGroup {
    /// Schemas.
    pub schemas: Vec<String>,
    /// Set by the server (the team id).
    #[serde(default)]
    pub id: Option<String>,
    /// The directory's id.
    #[serde(default)]
    pub external_id: Option<String>,
    /// Team name.
    pub display_name: String,
    /// Members.
    #[serde(default)]
    pub members: Vec<ScimMemberRef>,
    /// Set by the server.
    #[serde(default)]
    pub meta: Option<ScimMeta>,
}

/// A list (`GET /scim/v2/Users?filter=&startIndex=&count=`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScimListResponse {
    /// [`LIST_SCHEMA`].
    pub schemas: Vec<String>,
    /// Matches in all.
    pub total_results: u64,
    /// 1-based.
    pub start_index: u64,
    /// In this page.
    pub items_per_page: u64,
    /// Users or groups.
    #[serde(rename = "Resources")]
    pub resources: Vec<Value>,
}

/// One PATCH operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScimPatchOperation {
    /// `add`, `remove` or `replace` (any case).
    pub op: String,
    /// Attribute path, e.g. `active` or `members[value eq "…"]`.
    #[serde(default)]
    pub path: Option<String>,
    /// New value.
    #[serde(default)]
    pub value: Option<Value>,
}

/// `PATCH /scim/v2/Users/{scim_id}` and `/Groups/{scim_id}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScimPatchRequest {
    /// [`PATCH_SCHEMA`].
    pub schemas: Vec<String>,
    /// Operations, applied in order.
    #[serde(rename = "Operations")]
    pub operations: Vec<ScimPatchOperation>,
}

/// The error body of SCIM routes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScimError {
    /// [`ERROR_SCHEMA`].
    pub schemas: Vec<String>,
    /// HTTP status as a string.
    pub status: String,
    /// `invalidFilter`, `uniqueness`, `mutability`, ...
    #[serde(default)]
    pub scim_type: Option<String>,
    /// Safe message.
    pub detail: String,
}
