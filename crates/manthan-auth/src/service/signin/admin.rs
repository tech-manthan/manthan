//! The sign-in page's list of methods, the admin's identity providers, and the providers from
//! config.

use std::collections::BTreeMap;

use manthan_config::IdentityProviderConfig;
use manthan_db::{
    IdentityProviderPatch, IdentityProviderRow, IdpKind, IdpSource, NewIdentityProvider, Outcome,
    RepoError,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{IdpId, OrgId};
use manthan_protocol::manthan::signin::{
    CreateIdentityProvider, IdentityProvider as View, ProviderKind, SignInMethods, SignInProvider,
    UpdateIdentityProvider,
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::super::{Inner, require_admin};
use super::external::secret_context;
use super::{idp_kind, idp_preset, method_flag, provider_kind, provider_preset, sealing_off};
use crate::identity::GroupRoleRule;
use crate::text::free_text;
use crate::{AuthError, Principal, RequestMeta};

const MAX_PROVIDER_NAME: usize = 60;
const MAX_SETTINGS_BYTES: usize = 64 * 1024;
/// Never in `settings`: they belong in the sealed secret.
const SECRET_SETTINGS: [&str; 4] = ["client_secret", "bind_password", "secret", "private_key"];

fn view(row: &IdentityProviderRow) -> View {
    View {
        id: IdpId::from_uuid(row.id),
        object: "identity_provider".to_owned(),
        slug: row.slug.clone(),
        kind: provider_kind(row.kind),
        preset: row.preset.map(provider_preset),
        display_name: row.display_name.clone(),
        org_id: row.org_id.map(OrgId::from_uuid),
        enabled: row.enabled,
        source: match row.source {
            IdpSource::Config => "config",
            IdpSource::Admin => "admin",
        }
        .to_owned(),
        settings: row.settings.clone(),
        has_secret: row.secret_sealed.is_some(),
        jit_provisioning: row.jit_provisioning,
        created_at: row.created_at.as_secs(),
        updated_at: row.updated_at.as_secs(),
    }
}

fn bad_settings(message: &'static str) -> AuthError {
    AuthError::new(ErrorCode::InvalidBody)
        .param("settings")
        .message(message)
}

/// Shape checks that need no provider: an object, small, no secrets, readable group rules.
fn check_settings(settings: &Value) -> Result<(), AuthError> {
    let Value::Object(map) = settings else {
        return Err(bad_settings("settings must be an object."));
    };
    if settings.to_string().len() > MAX_SETTINGS_BYTES {
        return Err(bad_settings("settings are too large."));
    }
    if SECRET_SETTINGS.iter().any(|k| map.contains_key(*k)) {
        return Err(bad_settings(
            "Secrets do not go in settings: send them as `secret`, which is stored sealed.",
        ));
    }
    if let Some(rules) = map.get("group_roles") {
        let ok = serde_json::from_value::<Vec<GroupRoleRule>>(rules.clone()).is_ok();
        if !ok {
            return Err(bad_settings(
                "group_roles must be a list of {group, org, role} with role owner, admin, member \
                 or viewer.",
            ));
        }
    }
    Ok(())
}

impl Inner {
    pub(in crate::service) async fn methods(&self) -> Result<SignInMethods, AuthError> {
        let cx = EvalContext::default();
        let rows = self.repos.identity.providers(None).await?;
        let providers = rows
            .iter()
            .filter(|r| r.enabled && r.deleted_at.is_none() && r.kind != IdpKind::Saml)
            .filter(|r| self.method_enabled(method_flag(r.kind, r.preset)))
            .map(|r| SignInProvider {
                slug: r.slug.clone(),
                kind: provider_kind(r.kind),
                display_name: r.display_name.clone(),
                preset: r.preset.map(provider_preset),
            })
            .collect();
        Ok(SignInMethods {
            object: "sign_in_methods".to_owned(),
            password: self.flags.auth_providers_password_enabled(&cx),
            passkey: self.flags.auth_providers_passkey_enabled(&cx),
            magic_link: self.flags.auth_providers_magic_link_enabled(&cx),
            email_code: self.flags.auth_providers_email_code_enabled(&cx),
            providers,
        })
    }

    pub(in crate::service) async fn admin_providers(
        &self,
        who: &Principal,
    ) -> Result<Vec<View>, AuthError> {
        require_admin(who, &*self.flags)?;
        let rows = self.repos.identity.providers(None).await?;
        Ok(rows.iter().map(view).collect())
    }

    pub(in crate::service) async fn admin_provider(
        &self,
        who: &Principal,
        id: IdpId,
    ) -> Result<View, AuthError> {
        require_admin(who, &*self.flags)?;
        Ok(view(&self.repos.identity.provider(id.uuid()).await?))
    }

    /// Builds the provider from a row, to refuse settings it cannot work with.
    fn check_buildable(&self, row: &IdentityProviderRow) -> Result<(), AuthError> {
        if row.kind == IdpKind::Saml {
            return Err(AuthError::new(ErrorCode::NotImplemented)
                .param("kind")
                .message("SAML sign-in is not available in this version."));
        }
        match self.build_provider(row) {
            Ok(_) => Ok(()),
            Err(e) if e.code == ErrorCode::InternalError => Err(bad_settings(
                "These settings are incomplete or wrong for this provider.",
            )),
            Err(e) => Err(e),
        }
    }

    pub(in crate::service) async fn create_provider(
        &self,
        who: &Principal,
        req: CreateIdentityProvider,
        meta: &RequestMeta,
    ) -> Result<View, AuthError> {
        require_admin(who, &*self.flags)?;
        if !manthan_config::is_provider_slug(&req.slug) {
            return Err(AuthError::new(ErrorCode::InvalidBody)
                .param("slug")
                .message(
                    "Use 1 to 40 lowercase letters, digits, - or _, starting with a letter.",
                ));
        }
        let name = free_text(&req.display_name, MAX_PROVIDER_NAME, "display_name")?;
        if name.is_empty() {
            return Err(AuthError::new(ErrorCode::InvalidBody).param("display_name"));
        }
        let settings = if req.settings.is_null() {
            Value::Object(Map::new())
        } else {
            req.settings
        };
        check_settings(&settings)?;
        let id = Uuid::now_v7();
        let now = self.now();
        let secret_sealed = match req.secret.as_deref().filter(|s| !s.is_empty()) {
            Some(secret) => Some(
                self.sealer()
                    .seal(secret.as_bytes(), &secret_context(id))
                    .map_err(sealing_off)?,
            ),
            None => None,
        };
        let new = NewIdentityProvider {
            id,
            slug: req.slug,
            kind: idp_kind(req.kind),
            preset: req.preset.map(idp_preset),
            display_name: name,
            org_id: req.org_id.map(|o| o.uuid()),
            source: IdpSource::Admin,
            enabled: req.enabled,
            settings,
            secret_sealed,
            jit_provisioning: req.jit_provisioning,
            created_at: now,
        };
        let candidate = IdentityProviderRow {
            id,
            slug: new.slug.clone(),
            kind: new.kind,
            preset: new.preset,
            display_name: new.display_name.clone(),
            org_id: new.org_id,
            source: new.source,
            enabled: new.enabled,
            settings: new.settings.clone(),
            secret_sealed: new.secret_sealed.clone(),
            jit_provisioning: new.jit_provisioning,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };
        self.check_buildable(&candidate)?;
        let row = match self.repos.identity.create_provider(new).await {
            Err(RepoError::Conflict(_)) => {
                return Err(AuthError::new(ErrorCode::AlreadyExists).param("slug"));
            }
            Err(RepoError::ForeignKey(_)) => {
                return Err(AuthError::new(ErrorCode::InvalidBody).param("org_id"));
            }
            other => other?,
        };
        self.record(
            meta,
            who.actor(),
            "identity_provider.create",
            ("identity_provider", &IdpId::from_uuid(row.id)),
            Outcome::Success,
            json!({"slug": row.slug, "kind": provider_kind(row.kind), "enabled": row.enabled}),
        )
        .await?;
        Ok(view(&row))
    }

    pub(in crate::service) async fn update_provider(
        &self,
        who: &Principal,
        id: IdpId,
        req: UpdateIdentityProvider,
        meta: &RequestMeta,
    ) -> Result<View, AuthError> {
        require_admin(who, &*self.flags)?;
        let row = self.repos.identity.provider(id.uuid()).await?;
        let only_enabled = req.display_name.is_none()
            && req.settings.is_none()
            && req.secret.is_none()
            && !req.clear_secret
            && req.jit_provisioning.is_none();
        if row.source == IdpSource::Config && !only_enabled {
            return Err(AuthError::new(ErrorCode::ReadOnlyResource)
                .message("This provider comes from the server configuration: change it there."));
        }
        let display_name = match req.display_name {
            Some(name) => {
                let name = free_text(&name, MAX_PROVIDER_NAME, "display_name")?;
                if name.is_empty() {
                    return Err(AuthError::new(ErrorCode::InvalidBody).param("display_name"));
                }
                Some(name)
            }
            None => None,
        };
        if let Some(settings) = &req.settings {
            check_settings(settings)?;
        }
        let secret_sealed = match (
            req.secret.as_deref().filter(|s| !s.is_empty()),
            req.clear_secret,
        ) {
            (Some(secret), _) => Some(Some(
                self.sealer()
                    .seal(secret.as_bytes(), &secret_context(row.id))
                    .map_err(sealing_off)?,
            )),
            (None, true) => Some(None),
            (None, false) => None,
        };
        let mut candidate = row.clone();
        if let Some(settings) = &req.settings {
            candidate.settings = settings.clone();
        }
        if let Some(sealed) = &secret_sealed {
            candidate.secret_sealed = sealed.clone();
        }
        if row.source == IdpSource::Admin {
            self.check_buildable(&candidate)?;
        }
        let patch = IdentityProviderPatch {
            display_name,
            enabled: req.enabled,
            settings: req.settings,
            secret_sealed,
            jit_provisioning: req.jit_provisioning,
        };
        let updated = self
            .repos
            .identity
            .update_provider(row.id, patch, self.now())
            .await?;
        self.record(
            meta,
            who.actor(),
            "identity_provider.update",
            ("identity_provider", &id),
            Outcome::Success,
            json!({"enabled": updated.enabled, "secret_changed": req.clear_secret || req.secret.is_some()}),
        )
        .await?;
        Ok(view(&updated))
    }

    pub(in crate::service) async fn delete_provider(
        &self,
        who: &Principal,
        id: IdpId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        require_admin(who, &*self.flags)?;
        let row = self.repos.identity.provider(id.uuid()).await?;
        if row.source == IdpSource::Config {
            return Err(AuthError::new(ErrorCode::ReadOnlyResource)
                .message("This provider comes from the server configuration: remove it there."));
        }
        self.repos
            .identity
            .delete_provider(row.id, self.now())
            .await?;
        self.record(
            meta,
            who.actor(),
            "identity_provider.delete",
            ("identity_provider", &id),
            Outcome::Success,
            json!({"slug": row.slug}),
        )
        .await
    }

    /// Writes the `[auth.identity_providers]` of config as `source = config` rows; rows that left
    /// config are removed. Answers how many there are.
    pub(in crate::service) async fn sync_config_providers(
        &self,
        config: &BTreeMap<String, IdentityProviderConfig>,
    ) -> Result<usize, AuthError> {
        let now = self.now();
        let mut rows = Vec::with_capacity(config.len());
        for (slug, p) in config {
            let Some(kind) = p.kind else { continue };
            let display_name = if p.display_name.trim().is_empty() {
                slug.clone()
            } else {
                p.display_name.trim().to_owned()
            };
            rows.push(NewIdentityProvider {
                id: Uuid::now_v7(),
                slug: slug.clone(),
                kind: idp_kind(kind),
                preset: p.preset.map(idp_preset),
                display_name,
                org_id: None,
                source: IdpSource::Config,
                enabled: p.enabled,
                settings: Value::Object(p.settings.clone()),
                secret_sealed: None,
                jit_provisioning: p.jit_provisioning,
                created_at: now,
            });
        }
        let saved = match self.repos.identity.sync_config_providers(rows, now).await {
            Err(RepoError::Conflict(_)) => {
                tracing::error!(
                    "a provider slug in [auth.identity_providers] is already used by a provider \
                     an admin made; rename one of them"
                );
                return Err(ErrorCode::AlreadyExists.into());
            }
            other => other?,
        };
        for row in &saved {
            if row.kind == IdpKind::Saml {
                tracing::warn!(
                    slug = row.slug,
                    "SAML sign-in is not available in this version"
                );
            } else if let Err(error) = self.build_provider(row) {
                tracing::warn!(slug = row.slug, code = %error.code.as_str(), "a provider from config cannot be used");
            }
        }
        let _ = ProviderKind::Oidc;
        Ok(saved.len())
    }
}
