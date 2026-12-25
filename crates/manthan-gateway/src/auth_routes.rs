//! `/auth/*` (`docs/specs/api.md` § Auth): token delivery, cookies (`__Host-` names, ADR-0007),
//! the CSRF check of the two cookie routes, and the RFC 8628 device endpoints.

use axum::Json;
use axum::extract::{FromRequest, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use http::{HeaderMap, HeaderValue, header};
use manthan_auth::{IssuedTokens, RequestMeta, SignupOutcome, ct_eq};
use manthan_config::Secret;
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::{DeviceTokenError, DeviceTokenErrorCode, ErrorCode};
use manthan_protocol::manthan::SignupMode;
use manthan_protocol::manthan::auth::{
    AuthConfig, CaptchaConfig, ChangePasswordRequest, DeviceApproveRequest, DeviceApproveResponse,
    DeviceCodeRequest, DeviceCodeResponse, DeviceLookupResponse, DeviceTokenRequest,
    ForgotPasswordRequest, LoginRequest, RefreshRequest, ResetPasswordRequest, SignupRequest,
    TokenDelivery, TokenResponse, VerifyEmailRequest, WaitlistRequest, WaitlistedResponse,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::AppState;
use crate::authz::{Caller, Meta, header_text};
use crate::body::{self, ApiJson, ApiQuery};
use crate::error::ApiError;
use crate::v1::maintenance;

/// The refresh cookie: `HttpOnly; Secure; SameSite=Strict; Path=/auth`, host-only.
pub const REFRESH_COOKIE: &str = "manthan_refresh";

/// Path of the Turnstile widget script under `auth.turnstile.script_origin` (explicit rendering).
const TURNSTILE_SCRIPT_PATH: &str = "/turnstile/v0/api.js?render=explicit";

fn global() -> EvalContext {
    EvalContext::default()
}

/// `Set-Cookie` values for a login, sign-up or refresh in cookie mode.
fn cookies(state: &AppState, refresh: &str, csrf: &str, max_age: u64) -> [String; 2] {
    let secure = if state.site.https { "; Secure" } else { "" };
    [
        format!(
            "{REFRESH_COOKIE}={refresh}; HttpOnly{secure}; SameSite=Strict; Path=/auth; Max-Age={max_age}"
        ),
        format!(
            "{}={csrf}{secure}; SameSite=Strict; Path=/; Max-Age={max_age}",
            state.site.csrf_cookie()
        ),
    ]
}

fn clear_cookies(state: &AppState) -> [String; 2] {
    let secure = if state.site.https { "; Secure" } else { "" };
    [
        format!("{REFRESH_COOKIE}=; HttpOnly{secure}; SameSite=Strict; Path=/auth; Max-Age=0"),
        format!(
            "{}={secure}; SameSite=Strict; Path=/; Max-Age=0",
            state.site.csrf_cookie()
        ),
    ]
}

fn new_csrf() -> String {
    let bytes: [u8; 32] = rand::random();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The token response, with cookies in cookie mode (ADR-0007).
fn tokens(
    state: &AppState,
    issued: IssuedTokens,
    delivery: TokenDelivery,
    status: StatusCode,
) -> Response {
    let mut body = TokenResponse {
        token_type: "Bearer".to_owned(),
        access_token: issued.access_token.expose().clone(),
        expires_in: issued.access_expires_in.as_secs(),
        refresh_token: None,
        csrf_token: None,
        user: issued.user,
    };
    match delivery {
        TokenDelivery::Body => {
            body.refresh_token = Some(issued.refresh_token.into_inner());
            (status, Json(body)).into_response()
        }
        TokenDelivery::Cookie => {
            let csrf = issued.csrf_token.map_or_else(new_csrf, Secret::into_inner);
            let max_age = state
                .flags
                .auth_session_refresh_idle_ttl(&global())
                .as_secs();
            let set = cookies(state, issued.refresh_token.expose(), &csrf, max_age);
            body.csrf_token = Some(csrf);
            let mut response = (status, Json(body)).into_response();
            for cookie in set {
                if let Ok(value) = HeaderValue::from_str(&cookie) {
                    response.headers_mut().append(header::SET_COOKIE, value);
                }
            }
            response
        }
    }
}

/// Reads one cookie. Only `/auth/refresh` and `/auth/logout` call this.
fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

/// The CSRF check of the cookie routes: matching header (constant time), allowed `Origin` or
/// same-origin `Sec-Fetch-Site`, JSON content type (T-CSRF-01).
fn csrf_ok(state: &AppState, headers: &HeaderMap) -> bool {
    let sent = header_text(headers, "x-csrf-token");
    let stored = cookie(headers, state.site.csrf_cookie()).unwrap_or_default();
    if sent.is_empty() || !ct_eq(sent, stored) {
        return false;
    }
    let origin_ok = match headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        Some(origin) => state.site.origin_allowed(origin),
        None => matches!(header_text(headers, "sec-fetch-site"), "" | "same-origin"),
    };
    origin_ok && body::is_json(headers)
}

/// A JSON body that may be empty (`{}` assumed).
pub(crate) async fn optional_json<T: DeserializeOwned + Default>(
    state: &AppState,
    req: Request,
) -> Result<T, ApiError> {
    let bytes = body::read(state, req.into_body(), body::SMALL_BODY).await?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    body::parse(state, &bytes).await
}

/// Where the refresh token comes from: the body, or the cookie after the CSRF check.
fn refresh_token(
    state: &AppState,
    headers: &HeaderMap,
    from_body: Option<String>,
) -> Result<(Secret<String>, TokenDelivery), ApiError> {
    if let Some(token) = from_body {
        return Ok((Secret::new(token), TokenDelivery::Body));
    }
    let Some(token) = cookie(headers, REFRESH_COOKIE).filter(|t| !t.is_empty()) else {
        return Err(ApiError::new(ErrorCode::MissingCredentials));
    };
    if !csrf_ok(state, headers) {
        return Err(ApiError::new(ErrorCode::CsrfFailed));
    }
    Ok((Secret::new(token.to_owned()), TokenDelivery::Cookie))
}

/// `GET /auth/config`.
pub async fn config(State(state): State<AppState>) -> Json<AuthConfig> {
    let (f, who) = (&state.flags, global());
    let provider = f.auth_signup_captcha(&who);
    let provider = serde_json::to_value(provider)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "off".to_owned());
    // Set whenever a captcha is configured: a login may ask for one too.
    let site_key = state
        .site
        .captcha_origin
        .is_some()
        .then(|| state.config.auth.turnstile.site_key.clone());
    let script_url = state
        .site
        .captcha_origin
        .as_ref()
        .map(|origin| format!("{origin}{TURNSTILE_SCRIPT_PATH}"));
    let mode = f.auth_signup_mode(&who);
    Json(AuthConfig {
        signup_mode: mode,
        invites_enabled: f.auth_invites_enabled(&who),
        waitlist_enabled: waitlist_open(&state, &who),
        password_login: true,
        email_verification_required: f.auth_email_verification_required(&who),
        password_min_length: f.auth_password_min_length(&who),
        password_max_length: f.auth_password_max_length(&who),
        captcha: CaptchaConfig {
            provider,
            site_key,
            script_url,
        },
        device_flow: f.auth_device_flow_enabled(&who),
        theme: f.ui_theme(&who),
    })
}

/// Whether `POST /auth/waitlist` is open now (also in `GET /public/info`).
pub(crate) fn waitlist_open(state: &AppState, who: &EvalContext) -> bool {
    match state.flags.auth_signup_mode(who) {
        SignupMode::Approval => true,
        SignupMode::InviteOnly | SignupMode::Closed => state.flags.auth_waitlist_enabled(who),
        SignupMode::Open => false,
    }
}

/// `POST /auth/signup`.
///
/// # Errors
/// As in api.md.
pub async fn signup(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<SignupRequest>,
) -> Result<Response, ApiError> {
    maintenance(&state, &global())?;
    let delivery = req.token_delivery;
    match state.auth.signup(req, &meta).await? {
        SignupOutcome::Created(issued) => Ok(tokens(&state, issued, delivery, StatusCode::CREATED)),
        SignupOutcome::Waitlisted => Ok((
            StatusCode::ACCEPTED,
            Json(WaitlistedResponse {
                status: "waitlisted".to_owned(),
            }),
        )
            .into_response()),
        SignupOutcome::CheckEmail => Ok((
            StatusCode::ACCEPTED,
            Json(WaitlistedResponse {
                status: "check_email".to_owned(),
            }),
        )
            .into_response()),
    }
}

/// `POST /auth/login`.
///
/// # Errors
/// As in api.md.
pub async fn login(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<LoginRequest>,
) -> Result<Response, ApiError> {
    maintenance(&state, &global())?;
    let delivery = req.token_delivery;
    let issued = state.auth.login(req, &meta).await.inspect_err(|e| {
        if e.code == ErrorCode::TooManyAttempts {
            state.metrics.rate_limited(e.code);
        }
    })?;
    Ok(tokens(&state, issued, delivery, StatusCode::OK))
}

/// `POST /auth/refresh`: body mode, or cookie mode with the CSRF check.
///
/// # Errors
/// 401 `invalid_refresh_token`, `missing_credentials`; 403 `csrf_failed`.
pub async fn refresh(
    State(state): State<AppState>,
    Meta(meta): Meta,
    req: Request,
) -> Result<Response, ApiError> {
    let headers = req.headers().clone();
    let body: RefreshRequest = optional_json(&state, req).await?;
    let (token, mut delivery) = refresh_token(&state, &headers, body.refresh_token)?;
    if body.token_delivery == TokenDelivery::Body {
        delivery = TokenDelivery::Body;
    }
    let issued = state.auth.refresh(token, &meta).await?;
    Ok(tokens(&state, issued, delivery, StatusCode::OK))
}

/// The body of `/auth/logout` in body mode.
#[derive(Debug, Default, Deserialize)]
struct LogoutBody {
    #[serde(default)]
    refresh_token: Option<String>,
}

/// `POST /auth/logout`: 204 even for an invalid token; clears the cookies.
///
/// # Errors
/// 403 `csrf_failed`; 401 `missing_credentials`.
pub async fn logout(
    State(state): State<AppState>,
    Meta(meta): Meta,
    req: Request,
) -> Result<Response, ApiError> {
    let headers = req.headers().clone();
    let body: LogoutBody = optional_json(&state, req).await?;
    let (token, delivery) = refresh_token(&state, &headers, body.refresh_token)?;
    if let Err(error) = state.auth.logout(token, &meta).await {
        tracing::debug!(code = error.code.as_str(), "logout of an invalid token");
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    if delivery == TokenDelivery::Cookie {
        for cookie in clear_cookies(&state) {
            if let Ok(value) = HeaderValue::from_str(&cookie) {
                response.headers_mut().append(header::SET_COOKIE, value);
            }
        }
    }
    Ok(response)
}

/// `POST /auth/verify-email`.
///
/// # Errors
/// 400 `invalid_token`.
pub async fn verify_email(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<VerifyEmailRequest>,
) -> Result<Json<Value>, ApiError> {
    state
        .auth
        .verify_email(Secret::new(req.token), &meta)
        .await?;
    Ok(Json(json!({"email_verified": true})))
}

/// `POST /auth/verify-email/resend`: 202.
///
/// # Errors
/// 429 `too_many_attempts`.
pub async fn resend(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    caller.jwt()?;
    state
        .auth
        .resend_verification(&caller.principal, &caller.meta)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(json!({}))))
}

/// `POST /auth/password/forgot`: always 202.
///
/// # Errors
/// 429 `too_many_attempts` only.
pub async fn forgot(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<ForgotPasswordRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if let Err(error) = state.auth.forgot_password(&req.email, &meta).await
        && error.code == ErrorCode::TooManyAttempts
    {
        return Err(error.into());
    }
    Ok((StatusCode::ACCEPTED, Json(json!({}))))
}

/// `POST /auth/password/reset`.
///
/// # Errors
/// 400 `invalid_token`, `password_policy`.
pub async fn reset(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<ResetPasswordRequest>,
) -> Result<Json<Value>, ApiError> {
    state.auth.reset_password(req, &meta).await?;
    Ok(Json(json!({})))
}

/// `POST /auth/password/change`: not for device sessions.
///
/// # Errors
/// 401 `invalid_credentials`; 400 `password_policy`.
pub async fn change(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<ChangePasswordRequest>,
) -> Result<Json<Value>, ApiError> {
    caller.jwt_not_device()?;
    state
        .auth
        .change_password(&caller.principal, req, &caller.meta)
        .await?;
    Ok(Json(json!({})))
}

/// `POST /auth/waitlist`: always 202 when allowed.
///
/// # Errors
/// 403 `feature_disabled`; 400 `captcha_failed`; 429.
pub async fn waitlist(
    State(state): State<AppState>,
    Meta(meta): Meta,
    ApiJson(req): ApiJson<WaitlistRequest>,
) -> Result<(StatusCode, Json<WaitlistedResponse>), ApiError> {
    let who = global();
    maintenance(&state, &who)?;
    if !waitlist_open(&state, &who) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("auth.waitlist.enabled"));
    }
    if let Err(error) = state.accounts.join_waitlist(req, &meta).await {
        let shown = [
            ErrorCode::TooManyAttempts,
            ErrorCode::CaptchaFailed,
            ErrorCode::InvalidEmail,
            ErrorCode::InvalidBody,
            ErrorCode::EmailDomainNotAllowed,
        ];
        if shown.contains(&error.code) {
            return Err(error.into());
        }
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(WaitlistedResponse {
            status: "waitlisted".to_owned(),
        }),
    ))
}

/// An RFC 6749 §5.2 error answer.
fn rfc(code: DeviceTokenErrorCode, description: &str) -> Response {
    let status = if code == DeviceTokenErrorCode::InvalidClient {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::BAD_REQUEST
    };
    let body = DeviceTokenError {
        error: code,
        error_description: Some(description.to_owned()),
    };
    let mut response = (status, Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// JSON or `application/x-www-form-urlencoded` (RFC 8628 clients send forms).
async fn json_or_form<T: DeserializeOwned + Send>(state: &AppState, req: Request) -> Result<T, ()> {
    let form = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/x-www-form-urlencoded"));
    if form {
        // Bounded like every small body and under the body read timeout (L6).
        body::form::<T>(state, req.into_body(), body::SMALL_BODY)
            .await
            .map_err(|_| ())
    } else if body::is_json(req.headers()) {
        ApiJson::<T>::from_request(req, state)
            .await
            .map(|j| j.0)
            .map_err(|_| ())
    } else {
        Err(())
    }
}

fn device_meta(req: &Request) -> RequestMeta {
    let (parts, ()) = Request::new(()).into_parts();
    let mut parts = parts;
    parts.headers.clone_from(req.headers());
    parts.extensions.clone_from(req.extensions());
    Meta::from_parts(&parts).0
}

fn device_enabled(state: &AppState) -> Result<(), ApiError> {
    maintenance(&state.clone(), &global())?;
    if !state.flags.auth_device_flow_enabled(&global()) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("auth.device_flow.enabled"));
    }
    Ok(())
}

/// `POST /auth/device/code` (RFC 8628 §3.1).
///
/// # Errors
/// RFC `invalid_request` / `invalid_client`; 429 and 403 in the normal body.
pub async fn device_code(
    State(state): State<AppState>,
    req: Request,
) -> Result<Response, ApiError> {
    device_enabled(&state)?;
    let meta = device_meta(&req);
    let Ok(body) = json_or_form::<DeviceCodeRequest>(&state, req).await else {
        return Ok(rfc(
            DeviceTokenErrorCode::InvalidRequest,
            "The request is malformed.",
        ));
    };
    match state.auth.device_start(body, &meta).await {
        Ok(answer) => Ok(no_store(Json::<DeviceCodeResponse>(answer).into_response())),
        // Row 40 (c): an unknown `client_id` is RFC `invalid_client`.
        Err(e) if e.code == ErrorCode::InvalidBody && e.param == Some("client_id") => {
            Ok(rfc(DeviceTokenErrorCode::InvalidClient, "Unknown client."))
        }
        Err(e) if e.code == ErrorCode::InvalidBody => Ok(rfc(
            DeviceTokenErrorCode::InvalidRequest,
            "The request is malformed.",
        )),
        Err(e) => Err(e.into()),
    }
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `POST /auth/device/token` (RFC 8628 §3.4): every error in RFC format.
///
/// # Errors
/// Only 403 `feature_disabled` and 503 use the normal body.
pub async fn device_token(
    State(state): State<AppState>,
    req: Request,
) -> Result<Response, ApiError> {
    device_enabled(&state)?;
    let meta = device_meta(&req);
    let Ok(body) = json_or_form::<DeviceTokenRequest>(&state, req).await else {
        return Ok(rfc(
            DeviceTokenErrorCode::InvalidRequest,
            "The request is malformed.",
        ));
    };
    match state.auth.device_token(body, &meta).await {
        Ok(issued) => Ok(no_store(tokens(
            &state,
            issued,
            TokenDelivery::Body,
            StatusCode::OK,
        ))),
        Err(error) => {
            let text = error.error_description.unwrap_or_default();
            Ok(rfc(error.error, &text))
        }
    }
}

/// `POST /auth/device/approve`.
///
/// # Errors
/// 400 `invalid_user_code`; 409 `already_decided`; 429.
pub async fn device_approve(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<DeviceApproveRequest>,
) -> Result<Json<DeviceApproveResponse>, ApiError> {
    caller.jwt_not_device()?;
    Ok(Json(
        state
            .auth
            .device_decide(&caller.principal, req, &caller.meta)
            .await?,
    ))
}

/// The query of `/auth/device/lookup`.
#[derive(Debug, Deserialize)]
pub struct LookupQuery {
    /// Case-insensitive, dash optional.
    pub user_code: String,
}

/// `GET /auth/device/lookup`.
///
/// # Errors
/// 400 `invalid_user_code`; 429.
pub async fn device_lookup(
    State(state): State<AppState>,
    caller: Caller,
    ApiQuery(q): ApiQuery<LookupQuery>,
) -> Result<Json<DeviceLookupResponse>, ApiError> {
    caller.jwt()?;
    Ok(Json(
        state
            .auth
            .device_lookup(&caller.principal, &q.user_code, &caller.meta)
            .await?,
    ))
}
