//! `GET /public/info`: the data of the public front page (`docs/specs/api.md` § Public info).
//!
//! Unauthenticated, so it carries only what the front page shows anyway: the description, how to
//! get access, the base URL from `public_url`, whether the docs are served, and (flag
//! `ui.front_page.show_models`) the names of the models a new account gets. No secrets, no user
//! data, no internal hosts or paths. Throttled per client IP.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use manthan_auth::{AttemptDecision, AttemptKey, AttemptPolicy, ip_key};
use manthan_db::rows::PlanLimits;
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::public::{PublicInfo, PublicModel};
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
    // No IP (a Unix socket peer): one shared counter, like the auth throttles.
    let key = AttemptKey {
        scope: SCOPE,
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

    use super::public_models;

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
