//! `GET /public/info`: the data of the public front page (`docs/specs/api.md` § Public info), and
//! `GET /public/status`: the built-in status page (§ Public status).
//!
//! Unauthenticated, so they carry only what the front page shows anyway: the description, how to
//! get access, the base URL from `public_url`, whether the docs are served, and (flag
//! `ui.front_page.show_models`) the names of the models a new account gets; the status adds an
//! overall state and one state per model. No secrets, no user data, no internal hosts, paths,
//! queue numbers or error texts. Throttled per client IP.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, header};
use manthan_auth::{AttemptDecision, AttemptKey, AttemptPolicy, ip_key};
use manthan_db::rows::PlanLimits;
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::public::{PublicInfo, PublicModel};
use manthan_protocol::manthan::reports::{ModelStatus, PublicStatus, ServiceState};
use manthan_protocol::openai::ModelList;

use crate::AppState;
use crate::auth_routes::waitlist_open;
use crate::authz::Meta;
use crate::error::ApiError;

/// Requests per client IP per [`WINDOW`]. The front page asks once a minute or so; a constant,
/// like the other fixed public throttles.
pub const PER_IP: u32 = 60;
/// Window of [`PER_IP`].
pub const WINDOW: Duration = Duration::from_secs(60);
/// Limiter scope.
const SCOPE: &str = "public_info_ip";
/// Limiter scope of the status page; it shares [`PER_IP`] and [`WINDOW`].
const STATUS_SCOPE: &str = "public_status_ip";
/// How long a browser or a proxy may reuse a status answer.
pub const STATUS_MAX_AGE: &str = "public, max-age=15";

/// Refuses a client past [`PER_IP`] requests per [`WINDOW`] in `scope`.
fn throttle(
    state: &AppState,
    meta: &manthan_auth::RequestMeta,
    scope: &'static str,
) -> Result<(), ApiError> {
    // No IP (a Unix socket peer): one shared counter, like the auth throttles.
    let key = AttemptKey {
        scope,
        subject: meta.ip.map_or_else(|| "unknown".to_owned(), ip_key),
    };
    let policy = AttemptPolicy::Window {
        max: PER_IP,
        window: WINDOW,
    };
    if let AttemptDecision::Blocked { retry_after } = state.attempts.check(&key, &policy) {
        return Err(ApiError::new(ErrorCode::TooManyAttempts).retry_after(Some(retry_after)));
    }
    state.attempts.record_failure(&key, &policy);
    Ok(())
}

/// `GET /public/info`.
///
/// # Errors
/// 404 `not_found` while `features.front_page` is off; 429 `too_many_attempts` past
/// [`PER_IP`] requests per [`WINDOW`] from one client IP.
pub async fn info(
    State(state): State<AppState>,
    Meta(meta): Meta,
) -> Result<Json<PublicInfo>, ApiError> {
    let who = EvalContext::default();
    let f = &state.flags;
    if !f.features_front_page(&who) {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    throttle(&state, &meta, SCOPE)?;
    let models = if f.ui_front_page_show_models(&who) {
        Some(models(&state).await)
    } else {
        None
    };
    Ok(Json(PublicInfo {
        object: "public_info".to_owned(),
        description: f.ui_brand_description(&who).trim().to_owned(),
        signup_mode: f.auth_signup_mode(&who),
        waitlist_enabled: waitlist_open(&state, &who),
        base_url: format!("{}/v1", state.public_url.as_str().trim_end_matches('/')),
        docs_enabled: f.features_docs(&who),
        show_powered_by: f.ui_front_page_show_powered_by(&who),
        models,
    }))
}

/// `GET /public/status`.
///
/// # Errors
/// 403 `feature_disabled` while `ops.status_page.enabled` is off; 429 `too_many_attempts` past
/// [`PER_IP`] requests per [`WINDOW`] from one client IP.
pub async fn status(State(state): State<AppState>, Meta(meta): Meta) -> Result<Response, ApiError> {
    let who = EvalContext::default();
    let f = &state.flags;
    if !f.ops_status_page_enabled(&who) {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("ops.status_page.enabled"));
    }
    throttle(&state, &meta, STATUS_SCOPE)?;
    let models: Vec<ModelStatus> = models(&state)
        .await
        .into_iter()
        .map(|m| ModelStatus {
            state: model_state(&m.state),
            name: m.id,
        })
        .collect();
    let ready = state.ready.clone();
    let ready = ready.get(&state).await;
    let maintenance = f.ops_maintenance_enabled(&who);
    let note = f.ops_status_page_message(&who).trim().to_owned();
    let message = if !note.is_empty() {
        Some(note)
    } else if maintenance {
        Some(f.ops_maintenance_message(&who).trim().to_owned()).filter(|m| !m.is_empty())
    } else {
        None
    };
    let body = PublicStatus {
        object: "status".to_owned(),
        state: overall(maintenance, ready, &models),
        models,
        updated_at: state.clock.now().as_secs(),
        message,
    };
    let mut response = Json(body).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(STATUS_MAX_AGE),
    );
    Ok(response)
}

/// A model's state on the status page. `unloaded` models load on their first request, so they
/// count as working.
fn model_state(state: &str) -> ServiceState {
    match state {
        "ready" | "unloaded" => ServiceState::Operational,
        "error" => ServiceState::Down,
        _ => ServiceState::Degraded,
    }
}

/// The overall state: maintenance first, then readiness, then the models.
fn overall(maintenance: bool, ready: Result<(), &str>, models: &[ModelStatus]) -> ServiceState {
    if maintenance {
        return ServiceState::Maintenance;
    }
    match ready {
        Err(check) if check != "models" => return ServiceState::Down,
        _ => {}
    }
    let down = models
        .iter()
        .filter(|m| m.state == ServiceState::Down)
        .count();
    if !models.is_empty() && down == models.len() {
        ServiceState::Down
    } else if ready.is_err() || models.iter().any(|m| m.state != ServiceState::Operational) {
        ServiceState::Degraded
    } else {
        ServiceState::Operational
    }
}

/// The models an account on the sign-up plan (`plans.open_signup`) would see in `/v1/models`,
/// without aliases. Empty when that plan cannot be read: the page still works without them.
async fn models(state: &AppState) -> Vec<PublicModel> {
    let name = state.flags.plans_open_signup(&EvalContext::default());
    let plan = match state.repos.plans.get_by_name(&name).await {
        Ok(plan) => plan,
        Err(e) => {
            tracing::warn!(error = %e, "public info: the sign-up plan could not be read");
            return Vec::new();
        }
    };
    let who = EvalContext {
        plan: Some(plan.name.clone()),
        ..EvalContext::default()
    };
    let limits = PlanLimits {
        tokens_per_month: 0,
        plan_id: plan.id,
        name: plan.name,
        rpm: plan.rpm,
        tokens_per_day: plan.tokens_per_day,
        concurrent_streams: plan.concurrent_streams,
        max_context: plan.max_context,
        max_output_tokens: plan.max_output_tokens,
        allowed_models: plan.allowed_models,
        priority_max: plan.priority_max,
    };
    public_models(state.router.list_models(&who, &limits))
}

/// Names, capabilities and state only; aliases left out (they name the same models).
fn public_models(list: ModelList) -> Vec<PublicModel> {
    list.data
        .into_iter()
        .filter_map(|m| {
            let ext = m.manthan.unwrap_or_default();
            if ext.alias_of.is_some() {
                return None;
            }
            Some(PublicModel {
                id: m.id,
                capabilities: ext.capabilities,
                state: ext.state.unwrap_or_else(|| "unloaded".to_owned()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use manthan_protocol::openai::{Model, ModelExtension, ModelList};

    use manthan_protocol::manthan::reports::{ModelStatus, ServiceState};

    use super::{model_state, overall, public_models};

    fn status(state: ServiceState) -> ModelStatus {
        ModelStatus {
            name: "m".into(),
            state,
        }
    }

    #[test]
    fn the_overall_state_follows_maintenance_readiness_and_models() {
        use ServiceState::{Degraded, Down, Maintenance, Operational};
        let ok = [status(Operational), status(Operational)];
        let one_down = [status(Operational), status(Down)];
        let all_down = [status(Down)];
        assert_eq!(overall(true, Ok(()), &ok), Maintenance);
        assert_eq!(overall(false, Ok(()), &ok), Operational);
        assert_eq!(overall(false, Ok(()), &[]), Operational);
        assert_eq!(overall(false, Ok(()), &one_down), Degraded);
        assert_eq!(overall(false, Err("models"), &ok), Degraded);
        assert_eq!(overall(false, Err("models"), &all_down), Down);
        assert_eq!(overall(false, Err("database"), &ok), Down);
        assert_eq!(overall(false, Err("valkey"), &ok), Down);
        assert_eq!(model_state("ready"), Operational);
        assert_eq!(model_state("unloaded"), Operational);
        assert_eq!(model_state("loading"), Degraded);
        assert_eq!(model_state("error"), Down);
    }

    fn model(id: &str, ext: Option<&ModelExtension>) -> Model {
        serde_json::from_value(serde_json::json!({
            "id": id, "object": "model", "created": 1, "owned_by": "manthan",
            "manthan": ext,
        }))
        .unwrap()
    }

    #[test]
    fn aliases_and_private_details_are_left_out() {
        let ready = ModelExtension {
            alias_of: None,
            capabilities: vec!["chat".into(), "tools".into()],
            max_context: Some(8192),
            state: Some("ready".into()),
        };
        let alias = ModelExtension {
            alias_of: Some("a".into()),
            ..ready.clone()
        };
        let list = ModelList {
            object: "list".into(),
            data: vec![
                model("a", Some(&ready)),
                model("fast", Some(&alias)),
                model("b", None),
            ],
        };
        let out = public_models(list);
        let ids: Vec<_> = out.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(out[0].capabilities, ["chat", "tools"]);
        assert_eq!(out[0].state, "ready");
        assert_eq!(out[1].state, "unloaded");
        let json = serde_json::to_value(&out).unwrap();
        assert!(json[0].get("max_context").is_none() && json[0].get("owned_by").is_none());
    }
}
