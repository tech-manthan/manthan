//! `StaticFlags`: catalogue defaults plus values set by the test. No layers, no rules.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use manthan_db::RepoError;
use manthan_protocol::manthan::flags::{
    FlagExplanation, FlagLayer, FlagRule, LayerValue, RuleMatch,
};
use serde_json::Value;
use tokio::sync::watch;

use crate::{
    EvalContext, Evaluation, FlagAdmin, FlagDef, FlagError, Flags, ModelFlagDefaults, catalogue,
    definition,
};

/// A settable map of flag values over the catalogue defaults.
#[derive(Debug)]
pub struct StaticFlags {
    values: Mutex<BTreeMap<String, Value>>,
    models: Mutex<Vec<ModelFlagDefaults>>,
    version: watch::Sender<u64>,
}

impl Default for StaticFlags {
    fn default() -> Self {
        Self {
            values: Mutex::default(),
            models: Mutex::default(),
            version: watch::Sender::new(0),
        }
    }
}

impl StaticFlags {
    /// All defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Defaults plus these values, ready to share.
    ///
    /// # Panics
    /// On an unknown key.
    pub fn with<const N: usize>(values: [(&str, Value); N]) -> Arc<Self> {
        let flags = Self::new();
        for (key, value) in values {
            flags.set(key, value);
        }
        Arc::new(flags)
    }

    /// Sets a value and notifies subscribers.
    ///
    /// # Panics
    /// On an unknown key, so a typo fails the test.
    pub fn set(&self, key: &str, value: Value) {
        assert!(definition(key).is_some(), "unknown flag {key}");
        lock(&self.values).insert(key.to_owned(), value);
        self.version.send_modify(|v| *v += 1);
    }

    fn model_default(&self, key: &str) -> Option<Value> {
        let (name, leaf) = crate::split_model_key(key)?;
        let models = lock(&self.models);
        let m = models.iter().find(|m| m.name == name)?;
        Some(match leaf {
            "enabled" => m.enabled.into(),
            "allowed_plans" => m.allowed_plans.clone().into(),
            "load_mode" => serde_json::to_value(m.load_mode).ok()?,
            "idle_unload" => manthan_config::duration::format_duration(m.idle_unload).into(),
            "max_context" => m.max_context.into(),
            _ => return None,
        })
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Flags for StaticFlags {
    fn evaluate(&self, key: &str, _ctx: &EvalContext) -> Result<Evaluation, FlagError> {
        let def = definition(key).ok_or_else(|| FlagError::Unknown(key.to_owned()))?;
        if let Some(value) = lock(&self.values).get(key) {
            return Ok(Evaluation {
                value: value.clone(),
                source: FlagLayer::Override,
                rule_id: None,
            });
        }
        let value = self
            .model_default(key)
            .or_else(|| serde_json::from_str(def.default_json).ok())
            .unwrap_or_default();
        Ok(Evaluation {
            value,
            source: FlagLayer::Default,
            rule_id: None,
        })
    }

    fn explain(&self, key: &str, ctx: &EvalContext) -> Result<FlagExplanation, FlagError> {
        let e = self.evaluate(key, ctx)?;
        Ok(FlagExplanation {
            key: key.to_owned(),
            layers: vec![LayerValue {
                source: e.source,
                value: e.value.clone(),
            }],
            value: e.value,
            source: e.source,
            rule_id: None,
        })
    }

    fn client_flags(&self, ctx: &EvalContext) -> (BTreeMap<String, Value>, u64) {
        let flags = catalogue::FIXED
            .iter()
            .filter(|d| d.client_visible)
            .filter_map(|d| Some((d.key.to_owned(), self.evaluate(d.key, ctx).ok()?.value)))
            .collect();
        (flags, *self.version.borrow())
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }
}

#[async_trait]
impl FlagAdmin for StaticFlags {
    fn definitions(&self) -> Vec<(String, FlagDef)> {
        let mut out: Vec<_> = catalogue::FIXED
            .iter()
            .map(|d| (d.key.to_owned(), *d))
            .collect();
        for m in lock(&self.models).iter() {
            for d in catalogue::MODEL_TEMPLATES {
                out.push((d.key.replace("<name>", &m.name), *d));
            }
        }
        out
    }

    fn validate_value(&self, key: &str, value: &Value) -> Result<Value, FlagError> {
        definition(key)
            .map(|_| value.clone())
            .ok_or_else(|| FlagError::Unknown(key.to_owned()))
    }

    fn validate_rule(&self, key: &str, _: &RuleMatch, value: &Value) -> Result<Value, FlagError> {
        self.validate_value(key, value)
    }

    fn file_rules(&self, _key: &str) -> Vec<FlagRule> {
        Vec::new()
    }

    fn pending_restart(&self, _key: &str) -> bool {
        false
    }

    async fn refresh(&self) -> Result<(), RepoError> {
        Ok(())
    }

    fn set_models(&self, models: Vec<ModelFlagDefaults>) {
        *lock(&self.models) = models;
        self.version.send_modify(|v| *v += 1);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::FlagsExt;

    #[test]
    fn every_default_is_json_and_accessors_convert() {
        for d in catalogue::FIXED.iter().chain(catalogue::MODEL_TEMPLATES) {
            serde_json::from_str::<Value>(d.default_json).expect(d.key);
        }
        let flags = StaticFlags::with([("limits.max_images", json!(9))]);
        let ctx = EvalContext::default();
        assert_eq!(flags.limits_max_images(&ctx), 9);
        assert_eq!(flags.auth_session_access_ttl(&ctx).as_secs(), 900);
        assert_eq!(flags.auth_signup_captcha(&ctx), crate::CaptchaProvider::Off);
        assert_eq!(
            flags.auth_login_backoff_scope(&ctx),
            crate::BackoffScope::AccountIp
        );
        assert_eq!(
            flags.auth_invites_who_can_invite(&ctx),
            crate::WhoCanInvite::Admins
        );
        assert_eq!(
            flags.api_extra_params_allowlist(&ctx),
            ["top_k", "min_p", "repeat_penalty"]
        );
        assert!(flags.model_enabled("a.b", &ctx));
        let dynamic: &dyn Flags = &*flags;
        assert!(dynamic.features_tools(&ctx));
    }
}
