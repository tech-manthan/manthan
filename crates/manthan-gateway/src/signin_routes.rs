//! The sign-in methods beyond the password (`docs/specs/api.md` rows 93–119): the second step,
//! authenticator apps, passkeys, email links and codes, company and social providers, LDAP,
//! linked identities and the admin's identity providers.
//!
//! Every route that signs someone in answers the usual tokens, or **202** with `mfa_required`.
//! The provider callback is a browser navigation: it sets the cookies and redirects to the web
//! UI, with the pending second step or the error in the URL fragment.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Form, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, header};
use manthan_auth::identity::CallbackParams;
use manthan_auth::{AuthError, SignedIn};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{IdentityId, IdpId, PasskeyId};
use manthan_protocol::manthan::auth::{LoginRequest, TokenDelivery};
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::manthan::signin::{
    CreateIdentityProvider, EmailLoginFinish, EmailLoginStart, EmailLoginStarted, IdentityProvider,
    LdapLoginRequest, LinkedIdentity, MfaVerifyRequest, Passkey, PasskeyLoginFinish,
    PasskeyLoginStart, PasskeyOptions, PasskeyRegisterFinish, RecoveryCodes, RenamePasskey,
    SignInMethods, TotpCodeRequest, TotpDisableRequest, TotpSetup, TotpSetupRequest,
    UpdateIdentityProvider,
};

use crate::AppState;
use crate::admin::Admin;
use crate::auth_routes::{optional_json, tokens};
use crate::authz::{Caller, Meta};
use crate::body::{ApiJson, ApiPath};
use crate::error::ApiError;
use crate::v1::maintenance;

type Answer = Result<Response, ApiError>;

fn global() -> manthan_flags::EvalContext {
    manthan_flags::EvalContext::default()
}

/// Tokens (200), or 202 with the pending second step.
fn signed_in(state: &AppState, signed: SignedIn, delivery: TokenDelivery) -> Response {
    match signed {
        SignedIn::Tokens(issued) => tokens(state, issued, delivery, StatusCode::OK),
        SignedIn::SecondStep(step) => (StatusCode::ACCEPTED, Json(step)).into_response(),
    }
}

fn parse_id<T: std::str::FromStr>(text: &str) -> Result<T, ApiError> {
    text.parse().map_err(|_| ApiError::new(ErrorCode::NotFound))
}

/// `GET /auth/providers`.
///
/// # Errors
/// 500 only.
pub async fn providers(State(state): State<AppState>) -> Result<Json<SignInMethods>, ApiError> {
    Ok(Json(state.signin.methods().await?))
}

/// `POST /auth/login`: tokens, or 202 `mfa_required`.
///
/// # Errors
/// As in api.md.
pub async fn login(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<LoginRequest>,
) -> Answer {
    maintenance(&state, &global())?;
    let delivery = req.token_delivery;
    let signed = state
        .signin
        .password_login(req, &meta)
        .await
        .inspect_err(|e| {
            if e.code == ErrorCode::TooManyAttempts {
                state.metrics.rate_limited(e.code);
            }
        })?;
    Ok(signed_in(&state, signed, delivery))
}

/// `POST /auth/mfa/verify`.
///
/// # Errors
/// 400 `invalid_token` (expired or used), 401 `invalid_credentials` (wrong code).
pub async fn mfa_verify(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<MfaVerifyRequest>,
) -> Answer {
    let delivery = req.token_delivery;
    let signed = state.signin.mfa_verify(req, &meta).await?;
    Ok(signed_in(&state, signed, delivery))
}

/// The caller of a route that also works for a pending sign-in: absent credentials are fine,
/// wrong ones are not.
fn maybe(caller: Result<Caller, ApiError>) -> Result<Option<Caller>, ApiError> {
    match caller {
        Ok(caller) => {
            caller.jwt_not_device()?;
            Ok(Some(caller))
        }
        Err(e) if e.code == ErrorCode::MissingCredentials => Ok(None),
        Err(e) => Err(e),
    }
}

/// `POST /auth/totp/setup`: with an access token, or `{challenge_id}` of a sign-in that must set
/// up a second step first.
///
/// # Errors
/// 403 `feature_disabled`; 409 `already_exists`.
pub async fn totp_setup(
    State(state): State<AppState>,
    caller: Result<Caller, ApiError>,
    Meta(meta): Meta,
    req: axum::extract::Request,
) -> Result<Json<TotpSetup>, ApiError> {
    let caller = maybe(caller)?;
    let body: TotpSetupRequest = optional_json(&state, req).await?;
    let who = caller.as_ref().map(|c| &c.principal);
    Ok(Json(state.signin.totp_setup(who, body, &meta).await?))
}

/// `POST /auth/totp/enable`: answers the recovery codes, once.
///
/// # Errors
/// 401 `invalid_credentials` for a wrong code.
pub async fn totp_enable(
    State(state): State<AppState>,
    caller: Result<Caller, ApiError>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<TotpCodeRequest>,
) -> Result<Json<RecoveryCodes>, ApiError> {
    let caller = maybe(caller)?;
    let who = caller.as_ref().map(|c| &c.principal);
    Ok(Json(state.signin.totp_enable(who, req, &meta).await?))
}

/// `POST /auth/totp/disable`.
///
/// # Errors
/// 401 `invalid_credentials`; 422 `invalid_state_change` while a second step is required.
pub async fn totp_disable(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<TotpDisableRequest>,
) -> Result<StatusCode, ApiError> {
    caller.jwt_not_device()?;
    state
        .signin
        .totp_disable(&caller.principal, req, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /auth/recovery-codes/regenerate`.
///
/// # Errors
/// 401 `invalid_credentials`.
pub async fn regenerate_recovery_codes(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<TotpCodeRequest>,
) -> Result<Json<RecoveryCodes>, ApiError> {
    caller.jwt_not_device()?;
    let codes = state
        .signin
        .regenerate_recovery_codes(&caller.principal, req, &caller.meta)
        .await?;
    Ok(Json(codes))
}

/// `POST /auth/passkeys/register/start`.
///
/// # Errors
/// 403 `feature_disabled`.
pub async fn passkey_register_start(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<PasskeyOptions>, ApiError> {
    caller.jwt_not_device()?;
    let options = state
        .signin
        .passkey_register_start(&caller.principal, &caller.meta)
        .await?;
    Ok(Json(options))
}

/// `POST /auth/passkeys/register/finish`.
///
/// # Errors
/// 400 `invalid_body` when the credential does not check out.
pub async fn passkey_register_finish(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<PasskeyRegisterFinish>,
) -> Result<(StatusCode, Json<Passkey>), ApiError> {
    caller.jwt_not_device()?;
    let added = state
        .signin
        .passkey_register_finish(&caller.principal, req, &caller.meta)
        .await?;
    Ok((StatusCode::CREATED, Json(added)))
}

/// `POST /auth/passkeys/login/start`.
///
/// # Errors
/// 403 `feature_disabled`.
pub async fn passkey_login_start(
    State(state): State<AppState>,
    Meta(meta): Meta,
    req: axum::extract::Request,
) -> Result<Json<PasskeyOptions>, ApiError> {
    let body: PasskeyLoginStart = optional_json(&state, req).await?;
    Ok(Json(state.signin.passkey_login_start(body, &meta).await?))
}

/// `POST /auth/passkeys/login/finish`.
///
/// # Errors
/// 401 `invalid_credentials`.
pub async fn passkey_login_finish(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<PasskeyLoginFinish>,
) -> Answer {
    maintenance(&state, &global())?;
    let delivery = req.token_delivery;
    let signed = state.signin.passkey_login_finish(req, &meta).await?;
    Ok(signed_in(&state, signed, delivery))
}

/// `GET /v1/me/passkeys`.
///
/// # Errors
/// 401.
pub async fn passkeys(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ListPage<Passkey>>, ApiError> {
    caller.jwt_not_device()?;
    let list = state.signin.passkeys(&caller.principal).await?;
    Ok(Json(ListPage::new(list, false, None)))
}

/// `PATCH /v1/me/passkeys/{passkey_id}`.
///
/// # Errors
/// 404.
pub async fn rename_passkey(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
    ApiJson(req): ApiJson<RenamePasskey>,
) -> Result<Json<Passkey>, ApiError> {
    caller.jwt_not_device()?;
    let id: PasskeyId = parse_id(&id)?;
    Ok(Json(
        state
            .signin
            .rename_passkey(&caller.principal, id, req)
            .await?,
    ))
}

/// `DELETE /v1/me/passkeys/{passkey_id}`.
///
/// # Errors
/// 404; 409 `last_sign_in_method`.
pub async fn delete_passkey(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    caller.jwt_not_device()?;
    let id: PasskeyId = parse_id(&id)?;
    state
        .signin
        .delete_passkey(&caller.principal, id, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /auth/email-login/start`: always 202 with the same body.
///
/// # Errors
/// 400 `invalid_email`; 403 `feature_disabled`; 429.
pub async fn email_login_start(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<EmailLoginStart>,
) -> Result<(StatusCode, Json<EmailLoginStarted>), ApiError> {
    maintenance(&state, &global())?;
    let started = state.signin.email_login_start(req, &meta).await?;
    Ok((StatusCode::ACCEPTED, Json(started)))
}

/// `POST /auth/email-login/finish`.
///
/// # Errors
/// 400 `invalid_token`; 401 `invalid_credentials` for a wrong code.
pub async fn email_login_finish(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<EmailLoginFinish>,
) -> Answer {
    let delivery = req.token_delivery;
    let signed = state.signin.email_login_finish(req, &meta).await?;
    Ok(signed_in(&state, signed, delivery))
}

fn found(location: &str) -> Response {
    let mut response = StatusCode::FOUND.into_response();
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `GET /auth/sso/{provider}/start`: 302 to the provider.
///
/// # Errors
/// 403 `feature_disabled`; 404 for an unknown or disabled provider.
pub async fn sso_start(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiPath(slug): ApiPath<String>,
) -> Answer {
    maintenance(&state, &global())?;
    let to = state.signin.sso_start(&slug, &meta).await?;
    Ok(found(to.as_str()))
}

/// The web UI's sign-in page with `fragment`.
fn ui_login(state: &AppState, fragment: &str) -> String {
    let base = state.public_url.as_str().trim_end_matches('/');
    let ui = state.site.ui_base.trim_end_matches('/');
    format!("{base}{ui}/login#{fragment}")
}

/// Turns the end of a callback into the browser's next stop.
fn after_callback(state: &AppState, result: Result<SignedIn, AuthError>) -> Response {
    match result {
        Ok(SignedIn::Tokens(issued)) => {
            let json = tokens(state, issued, TokenDelivery::Cookie, StatusCode::OK);
            let base = state.public_url.as_str().trim_end_matches('/');
            let mut response = found(&format!(
                "{base}{}/",
                state.site.ui_base.trim_end_matches('/')
            ));
            for cookie in json.headers().get_all(header::SET_COOKIE) {
                response
                    .headers_mut()
                    .append(header::SET_COOKIE, cookie.clone());
            }
            response
        }
        Ok(SignedIn::SecondStep(step)) => {
            let methods: Vec<&str> = step
                .methods
                .iter()
                .map(|m| match m {
                    manthan_protocol::manthan::signin::MfaMethod::Totp => "totp",
                    manthan_protocol::manthan::signin::MfaMethod::RecoveryCode => "recovery_code",
                    manthan_protocol::manthan::signin::MfaMethod::Passkey => "passkey",
                })
                .collect();
            let fragment = format!(
                "mfa={}&methods={}&setup={}",
                step.challenge_id,
                methods.join(","),
                u8::from(step.setup_required)
            );
            found(&ui_login(state, &fragment))
        }
        Err(error) => found(&ui_login(state, &format!("error={}", error.code.as_str()))),
    }
}

/// `GET /auth/callback/{provider}`: back from the provider.
pub async fn callback_get(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiPath(slug): ApiPath<String>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    let result = state
        .signin
        .sso_finish(&slug, CallbackParams(params), &meta)
        .await;
    after_callback(&state, result)
}

/// `POST /auth/callback/{provider}`: back from the provider as a form post
/// (`response_mode=form_post`).
pub async fn callback_post(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiPath(slug): ApiPath<String>,
    Form(params): Form<BTreeMap<String, String>>,
) -> Response {
    let result = state
        .signin
        .sso_finish(&slug, CallbackParams(params), &meta)
        .await;
    after_callback(&state, result)
}

/// `POST /auth/ldap/{provider}/login`.
///
/// # Errors
/// 401 `invalid_credentials`; 403 `feature_disabled`; 429.
pub async fn ldap_login(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiPath(slug): ApiPath<String>,
    ApiJson(req): ApiJson<LdapLoginRequest>,
) -> Answer {
    maintenance(&state, &global())?;
    let delivery = req.token_delivery;
    let signed = state.signin.ldap_login(&slug, req, &meta).await?;
    Ok(signed_in(&state, signed, delivery))
}

/// `GET /v1/me/identities`.
///
/// # Errors
/// 401.
pub async fn identities(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ListPage<LinkedIdentity>>, ApiError> {
    caller.jwt_not_device()?;
    let list: Vec<LinkedIdentity> = state.signin.identities(&caller.principal).await?;
    Ok(Json(ListPage::new(list, false, None)))
}

/// `DELETE /v1/me/identities/{identity_id}`.
///
/// # Errors
/// 404; 409 `last_sign_in_method`.
pub async fn unlink_identity(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    caller.jwt_not_device()?;
    let id: IdentityId = parse_id(&id)?;
    state
        .signin
        .unlink_identity(&caller.principal, id, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /admin/identity-providers`.
///
/// # Errors
/// 403 `admin_required`.
pub async fn admin_providers(
    State(state): State<AppState>,
    Admin(caller): Admin,
) -> Result<Json<ListPage<IdentityProvider>>, ApiError> {
    let list: Vec<IdentityProvider> = state.signin.admin_providers(&caller.principal).await?;
    Ok(Json(ListPage::new(list, false, None)))
}

/// `GET /admin/identity-providers/{idp_id}`.
///
/// # Errors
/// 404.
pub async fn admin_provider(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<IdentityProvider>, ApiError> {
    let id: IdpId = parse_id(&id)?;
    Ok(Json(
        state.signin.admin_provider(&caller.principal, id).await?,
    ))
}

/// `POST /admin/identity-providers`.
///
/// # Errors
/// 400 `invalid_body`; 409 `already_exists`; 501 for SAML.
pub async fn create_provider(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiJson(req): ApiJson<CreateIdentityProvider>,
) -> Result<(StatusCode, Json<IdentityProvider>), ApiError> {
    let row = state
        .signin
        .create_provider(&caller.principal, req, &caller.meta)
        .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

/// `PATCH /admin/identity-providers/{idp_id}`.
///
/// # Errors
/// 404; 409 `read_only_resource` for config providers (except `enabled`).
pub async fn update_provider(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    ApiJson(req): ApiJson<UpdateIdentityProvider>,
) -> Result<Json<IdentityProvider>, ApiError> {
    let id: IdpId = parse_id(&id)?;
    Ok(Json(
        state
            .signin
            .update_provider(&caller.principal, id, req, &caller.meta)
            .await?,
    ))
}

/// `DELETE /admin/identity-providers/{idp_id}`.
///
/// # Errors
/// 404; 409 `read_only_resource` for config providers.
pub async fn delete_provider(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id: IdpId = parse_id(&id)?;
    state
        .signin
        .delete_provider(&caller.principal, id, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
