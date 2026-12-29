//! Checks flag values and targeting rules against the registry.

use std::collections::BTreeMap;

use manthan_config::duration::{format_duration, parse_duration};
use manthan_protocol::ids::UserId;
use manthan_protocol::manthan::flags::{FlagScope, FlagType, RuleMatch};
use manthan_protocol::openai::validate::FORWARDABLE_PARAMS;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{EvalContext, FlagDef, FlagError, ModelFlagDefaults, definition, split_model_key};

/// Buckets of a percentage rollout (basis points).
const BUCKETS: u64 = 10_000;
const MAX_STRING_CHARS: usize = 1000;
/// Longest duration any flag may hold (about 31 years), so adding one to a date cannot overflow.
const MAX_DURATION_MS: u128 = 1_000_000_000_000;
/// Durations without a declared range where the spec gives `0s` a meaning.
const ZERO_MEANS_NEVER: [&str; 3] = [
    "auth.api_keys.default_expiry",
    "auth.api_keys.max_expiry",
    "models.<name>.idle_unload",
];

fn invalid(key: &str, reason: impl Into<String>) -> FlagError {
    FlagError::InvalidValue {
        key: key.to_owned(),
        reason: reason.into(),
    }
}

/// The registry plus what is known at run time: the models and whether CAPTCHA keys exist.
#[derive(Debug, Clone, Default)]
pub struct Checker {
    pub models: BTreeMap<String, ModelFlagDefaults>,
    pub turnstile_configured: bool,
}

impl Checker {
    /// The definition of a fixed flag, or of a flag of a known model.
    pub fn definition(&self, key: &str) -> Result<&'static FlagDef, FlagError> {
        let unknown = || FlagError::Unknown(key.to_owned());
        let def = definition(key).ok_or_else(unknown)?;
        if def.key != key {
            let (model, _) = split_model_key(key).ok_or_else(unknown)?;
            self.models.get(model).ok_or_else(unknown)?;
        }
        Ok(def)
    }

    /// Checks a value someone wants to set. Stricter than [`Checker::stored_value`]: the value
    /// must also work with the current configuration.
    pub fn new_value(&self, key: &str, value: &Value) -> Result<Value, FlagError> {
        if key == "auth.signup.captcha" && value == "turnstile" && !self.turnstile_configured {
            return Err(invalid(
                key,
                "turnstile needs config auth.turnstile.site_key and a secret",
            ));
        }
        self.stored_value(key, value)
    }

    /// Checks type, range and allowed values; returns the canonical form.
    pub fn stored_value(&self, key: &str, value: &Value) -> Result<Value, FlagError> {
        let def = self.definition(key)?;
        canonical(def, value).map_err(|reason| invalid(key, reason))
    }

    /// Checks the condition of a new rule, then its value.
    pub fn rule(&self, key: &str, c: &RuleMatch, value: &Value) -> Result<Value, FlagError> {
        self.stored_rule(key, c, value)?;
        self.new_value(key, value)
    }

    /// As [`Checker::rule`], for a rule that was accepted earlier.
    pub fn stored_rule(&self, key: &str, c: &RuleMatch, v: &Value) -> Result<Value, FlagError> {
        let def = self.definition(key)?;
        check_condition(def, c).map_err(|reason| invalid(key, reason))?;
        self.stored_value(key, v)
    }
}

fn canonical(def: &FlagDef, value: &Value) -> Result<Value, String> {
    let wrong_type = |expected: &str| format!("expected {expected}");
    match def.flag_type {
        FlagType::Bool => match value {
            Value::Bool(_) => Ok(value.clone()),
            _ => Err(wrong_type("true or false")),
        },
        FlagType::Int => {
            let n = value.as_i64().ok_or_else(|| wrong_type("a whole number"))?;
            // Only the per-model context has no declared range; it is a positive u32 column.
            let (min, max) = (def.min.unwrap_or(1), def.max.unwrap_or(i32::MAX as u64));
            match u64::try_from(n) {
                Ok(u) if (min..=max).contains(&u) => Ok(u.into()),
                _ => Err(format!("must be between {min} and {max}")),
            }
        }
        FlagType::Enum => {
            let text = value.as_str().ok_or_else(|| wrong_type("text"))?;
            if def.key == "auth.signup.captcha" && text == "hcaptcha" {
                return Err("hcaptcha is not implemented yet".into());
            }
            if def.allowed.contains(&text) {
                Ok(text.into())
            } else {
                Err(format!("must be one of {}", def.allowed.join(", ")))
            }
        }
        FlagType::String => {
            let text = value.as_str().ok_or_else(|| wrong_type("text"))?;
            if def.key.starts_with(crate::theme::PREFIX) {
                crate::theme::check(def.key, text)?;
                return Ok(text.into());
            }
            check_text(text)?;
            let required = def.key.starts_with("plans.") || def.key == "ops.log_level";
            if required && text.trim().is_empty() {
                return Err("must not be empty".into());
            }
            if matches!(def.key, "ui.brand.description" | "ops.status_page.message") {
                check_line(text)?;
            }
            Ok(text.into())
        }
        FlagType::Duration => {
            let text = value
                .as_str()
                .ok_or_else(|| wrong_type("a duration such as \"15m\""))?;
            let d = parse_duration(text).map_err(|e| e.to_string())?;
            let floor = u64::from(!ZERO_MEANS_NEVER.contains(&def.key));
            let min = u128::from(def.min.unwrap_or(floor));
            let max = def.max.map_or(MAX_DURATION_MS, u128::from);
            if (min..=max).contains(&d.as_millis()) {
                Ok(format_duration(d).into())
            } else if d.is_zero() {
                Err("must be longer than 0s".into())
            } else {
                Err(format!("must be between {min}ms and {max}ms"))
            }
        }
        FlagType::List => {
            let items = value
                .as_array()
                .ok_or_else(|| wrong_type("a list of text"))?;
            let items: Result<Vec<Value>, String> = items
                .iter()
                .map(|item| {
                    let text = item.as_str().ok_or_else(|| wrong_type("a list of text"))?;
                    check_text(text)?;
                    list_item(def.key, text).map(Value::from)
                })
                .collect();
            Ok(Value::Array(items?))
        }
        FlagType::Json if def.key == AGENT_POLICY => {
            if !value.is_object() {
                return Err(wrong_type("a JSON object (a settings file)"));
            }
            if value.to_string().len() > MAX_AGENT_POLICY_BYTES {
                return Err(format!(
                    "must be at most {} KiB",
                    MAX_AGENT_POLICY_BYTES / 1024
                ));
            }
            Ok(value.clone())
        }
        FlagType::Json => Ok(value.clone()),
    }
}

/// `agent.policy`: the agent's org settings, served by `GET /v1/agent/policy`.
const AGENT_POLICY: &str = "agent.policy";

/// Largest `agent.policy` body (compact JSON).
const MAX_AGENT_POLICY_BYTES: usize = 64 * 1024;

fn check_text(text: &str) -> Result<(), String> {
    if text.chars().count() > MAX_STRING_CHARS {
        return Err(format!("must be at most {MAX_STRING_CHARS} characters"));
    }
    Ok(())
}

/// Characters a one-line public text may have (`ui.brand.description`,
/// `ops.status_page.message`).
const MAX_LINE_CHARS: usize = 200;

/// One line of plain text: short, no control characters (newlines included).
fn check_line(text: &str) -> Result<(), String> {
    if text.chars().count() > MAX_LINE_CHARS {
        return Err(format!("must be at most {MAX_LINE_CHARS} characters"));
    }
    if text.chars().any(char::is_control) {
        return Err("must be one line without control characters".into());
    }
    Ok(())
}

/// Rules for the items of particular lists.
fn list_item(key: &str, text: &str) -> Result<String, String> {
    match key {
        "api.extra_params_allowlist" if !FORWARDABLE_PARAMS.contains(&text) => Err(format!(
            "`{text}` cannot be forwarded; allowed: {}",
            FORWARDABLE_PARAMS.join(", ")
        )),
        // Compared exactly and in lowercase, so a wrong form would silently never match.
        "auth.signup.email_domains_allow" | "auth.signup.email_domains_deny" => {
            let domain = text.trim().to_lowercase();
            if domain.is_empty() || domain.contains(['@', '*', ' ', '/']) {
                return Err(format!("`{text}` is not a domain such as example.com"));
            }
            Ok(domain)
        }
        _ => Ok(text.to_owned()),
    }
}

fn check_condition(def: &FlagDef, c: &RuleMatch) -> Result<(), String> {
    let fields = [
        (
            "users",
            FlagScope::User,
            c.users.as_ref().map(Vec::is_empty),
        ),
        (
            "roles",
            FlagScope::Role,
            c.roles.as_ref().map(Vec::is_empty),
        ),
        (
            "plans",
            FlagScope::Plan,
            c.plans.as_ref().map(Vec::is_empty),
        ),
        ("percent", FlagScope::Percent, c.percent.map(|_| false)),
    ];
    if fields.iter().all(|(_, _, present)| present.is_none()) {
        return Err("a rule needs at least one condition".into());
    }
    for (name, scope, present) in fields {
        let Some(empty) = present else { continue };
        if !def.scopes.contains(&scope) {
            return Err(format!("rules on this flag cannot match on `{name}`"));
        }
        if empty {
            return Err(format!("`{name}` must not be empty"));
        }
    }
    if c.percent.is_some_and(|p| u64::from(p) > BUCKETS) {
        return Err("`percent` must be between 0 and 10000".into());
    }
    Ok(())
}

/// The caller's bucket in `0..10_000`: stable across restarts and nodes (ADR-0010). Changing this
/// moves users between rollout groups.
pub fn bucket(key: &str, user: UserId) -> u64 {
    let digest = Sha256::digest(format!("{key}:{user}"));
    let head = digest
        .iter()
        .take(8)
        .fold(0_u64, |n, byte| n << 8 | u64::from(*byte));
    head % BUCKETS
}

/// All fields present in the condition match the context.
pub fn matches(key: &str, c: &RuleMatch, ctx: &EvalContext) -> bool {
    let any = c.users.is_some() || c.roles.is_some() || c.plans.is_some() || c.percent.is_some();
    any && c
        .users
        .as_ref()
        .is_none_or(|l| ctx.user_id.is_some_and(|u| l.contains(&u)))
        && c.roles
            .as_ref()
            .is_none_or(|l| ctx.role.is_some_and(|r| l.contains(&r)))
        && c.plans
            .as_ref()
            .is_none_or(|l| ctx.plan.as_ref().is_some_and(|p| l.contains(p)))
        && c.percent
            .is_none_or(|p| ctx.user_id.is_some_and(|u| bucket(key, u) < u64::from(p)))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn set(key: &str, value: &Value) -> Result<Value, FlagError> {
        Checker::default().new_value(key, value)
    }

    #[test]
    fn values_are_checked_and_made_canonical() {
        for (key, value, canonical) in [
            ("auth.session.access_ttl", json!("60s"), json!("1m")),
            ("auth.api_keys.max_expiry", json!("0s"), json!("0s")),
            ("limits.max_images", json!(0), json!(0)),
            (
                "auth.signup.email_domains_allow",
                json!(["Example.COM"]),
                json!(["example.com"]),
            ),
        ] {
            assert_eq!(set(key, &value).unwrap(), canonical, "{key}");
        }
        for (key, value) in [
            ("features.tools", json!("true")),
            ("features.tools", json!(1)),
            ("limits.max_images", json!(65)),
            ("limits.max_images", json!(-1)),
            ("limits.max_images", json!(1.5)),
            ("auth.session.access_ttl", json!("16m")),
            ("auth.session.access_ttl", json!(60)),
            ("auth.login.lockout_base", json!("0s")),
            ("auth.login.lockout_base", json!("99999999d")),
            ("auth.signup.captcha", json!("hcaptcha")),
            ("auth.signup.captcha", json!("turnstile")),
            ("auth.signup.email_domains_allow", json!(["a@b.c"])),
            ("auth.signup.email_domains_allow", json!("b.c")),
            ("auth.signup.email_domains_allow", json!([1])),
            ("ops.maintenance.message", json!("x".repeat(1001))),
            ("plans.invited", json!(" ")),
        ] {
            let e = set(key, &value).unwrap_err();
            assert!(matches!(e, FlagError::InvalidValue { .. }), "{key} {value}");
        }
        assert!(matches!(
            set("models.ghost.enabled", &json!(true)),
            Err(FlagError::Unknown(_))
        ));
        let configured = Checker {
            turnstile_configured: true,
            ..Checker::default()
        };
        assert!(
            configured
                .new_value("auth.signup.captcha", &json!("turnstile"))
                .is_ok()
        );
    }

    #[test]
    fn the_front_page_description_is_one_short_line() {
        for key in ["ui.brand.description", "ops.status_page.message"] {
            one_short_line(key);
        }
    }

    fn one_short_line(key: &str) {
        assert!(set(key, &json!("")).is_ok());
        assert!(set(key, &json!("Private models for the research group.")).is_ok());
        assert!(set(key, &json!("x".repeat(200))).is_ok());
        for bad in [
            json!("x".repeat(201)),
            json!("two\nlines"),
            json!("tab\there"),
            json!(5),
        ] {
            let e = set(key, &bad).unwrap_err();
            assert!(matches!(e, FlagError::InvalidValue { .. }), "{bad}");
        }
    }

    /// Threat: T-SIDE-08
    #[test]
    fn extra_params_allowlist_rejects_control_parameters() {
        let key = "api.extra_params_allowlist";
        assert!(set(key, &json!(["top_k", "typical_p"])).is_ok());
        for bad in ["n_predict", "grammar", "id_slot", "cache_prompt", "lora"] {
            assert!(set(key, &json!(["top_k", bad])).is_err(), "{bad}");
        }
    }

    #[test]
    fn buckets_never_move() {
        let user = UserId::from_uuid(Uuid::from_u128(0x01a2_8b99_2800_7000_8000_0000_0000_002a));
        // Computed independently: int(sha256(f"{key}:{user}")[:16], 16) % 10000.
        assert_eq!(bucket("features.tools", user), 4849);
        assert_eq!(bucket("features.vision", user), 8597);
    }

    proptest! {
        #[test]
        fn a_rollout_only_grows(id in any::<u128>(), low in 0_u16..=10_000, high in 0_u16..=10_000) {
            let (low, high) = (low.min(high), low.max(high));
            let ctx = EvalContext {
                user_id: Some(UserId::from_uuid(Uuid::from_u128(id))),
                ..EvalContext::default()
            };
            let hit = |p| {
                let c = RuleMatch { percent: Some(p), ..RuleMatch::default() };
                matches("features.tools", &c, &ctx)
            };
            prop_assert!(!hit(low) || hit(high));
            prop_assert!(!hit(0) && hit(10_000));
        }
    }
}
