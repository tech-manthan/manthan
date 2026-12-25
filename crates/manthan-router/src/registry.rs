//! The models and aliases of the database, and who may use them.

use std::collections::BTreeMap;

use manthan_db::{AliasRow, ModelRepo, ModelRow, PlanLimits, RepoError};
use manthan_flags::{EvalContext, Flags, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::admin::BackendKind;
use serde::de::DeserializeOwned;

/// An immutable snapshot; a reload replaces it.
#[derive(Default)]
pub struct Registry {
    pub models: BTreeMap<String, ModelRow>,
    /// Alias → model name.
    pub aliases: BTreeMap<String, String>,
    /// LoRA adapter → base model name.
    pub adapters: BTreeMap<String, String>,
}

impl Registry {
    pub async fn load(repo: &dyn ModelRepo) -> Result<Self, RepoError> {
        Ok(Self::new(
            repo.list(false).await?,
            repo.list_aliases().await?,
        ))
    }

    fn new(rows: Vec<ModelRow>, aliases: Vec<AliasRow>) -> Self {
        let aliases = aliases.into_iter().filter_map(|a| {
            let model = rows.iter().find(|m| m.id == a.model_id)?;
            Some((a.alias, model.name.clone()))
        });
        let adapters = rows.iter().flat_map(|m| {
            let base = m.name.clone();
            m.settings
                .lora_adapters
                .iter()
                .map(move |a| (a.clone(), base.clone()))
        });
        let adapters = adapters.collect();
        Self {
            aliases: aliases.collect(),
            adapters,
            models: rows.into_iter().map(|m| (m.name.clone(), m)).collect(),
        }
    }

    /// The model with this name or alias, or, with `adapters`, the base of this LoRA adapter.
    pub fn find(&self, requested: &str, adapters: bool) -> Option<&ModelRow> {
        self.models
            .get(requested)
            .or_else(|| self.models.get(self.aliases.get(requested)?))
            .or_else(|| {
                adapters
                    .then(|| self.models.get(self.adapters.get(requested)?))
                    .flatten()
            })
    }

    /// The name of a model or alias.
    pub fn name_of(&self, requested: &str) -> Option<&str> {
        self.find(requested, false).map(|m| m.name.as_str())
    }
}

/// The capabilities of a model, with `json_schema` added for engines that constrain output to a
/// schema (llama.cpp grammars, vLLM and SGLang guided decoding, the mock). An `openai_compat`
/// model of an unknown engine has it only when its row says so.
pub fn capabilities(model: &ModelRow) -> Vec<String> {
    use manthan_config::ModelEngine;
    let mut caps = model.capabilities.clone();
    let constrained = match model.backend {
        BackendKind::LlamaServer | BackendKind::Mock => true,
        BackendKind::OpenaiCompat => matches!(
            model.settings.engine,
            Some(ModelEngine::LlamaServer | ModelEngine::Vllm | ModelEngine::Sglang)
        ),
    };
    let chat = caps.iter().any(|c| c == "chat");
    if constrained && chat && !caps.iter().any(|c| c == "json_schema") {
        caps.push("json_schema".to_owned());
    }
    caps
}

/// `models.<name>.<leaf>`, or the value of the row while the flags do not know the model yet.
fn flag<T: DeserializeOwned>(
    flags: &dyn Flags,
    model: &ModelRow,
    leaf: &str,
    who: &EvalContext,
) -> Option<T> {
    let key = format!("models.{}.{leaf}", model.name);
    serde_json::from_value(flags.evaluate(&key, who).ok()?.value).ok()
}

fn listed(list: &[String], name: &str) -> bool {
    list.iter().any(|x| x == "*" || x == name)
}

/// Errors: `model_not_found` (disabled), `model_not_allowed`.
pub fn check_access(
    flags: &dyn Flags,
    model: &ModelRow,
    who: &EvalContext,
    plan: &PlanLimits,
) -> Result<(), ErrorCode> {
    if !flag(flags, model, "enabled", who).unwrap_or(model.enabled) {
        return Err(ErrorCode::ModelNotFound);
    }
    let plans = flag(flags, model, "allowed_plans", &EvalContext::default());
    let plans: Vec<String> = plans.unwrap_or_else(|| model.allowed_plans.clone());
    if listed(&plan.allowed_models, &model.name) && listed(&plans, &plan.name) {
        Ok(())
    } else {
        Err(ErrorCode::ModelNotAllowed)
    }
}

/// The smallest of the model's cap, the plan's, and what one slot of a local backend holds.
pub fn max_context(
    flags: &dyn Flags,
    model: &ModelRow,
    who: &EvalContext,
    plan: &PlanLimits,
) -> u32 {
    let slot = match model.backend {
        BackendKind::OpenaiCompat => u32::MAX,
        BackendKind::LlamaServer | BackendKind::Mock => {
            model.ctx_size / model.settings.parallel.max(1)
        }
    };
    let cap = flag(flags, model, "max_context", who).unwrap_or(model.max_context);
    cap.min(plan.max_context).min(slot)
}

/// The smallest of the model's cap, the plan's and `limits.max_output_tokens`.
pub fn max_output_tokens(
    flags: &dyn Flags,
    model: &ModelRow,
    who: &EvalContext,
    plan: &PlanLimits,
) -> u32 {
    model
        .max_output_tokens
        .min(plan.max_output_tokens)
        .min(flags.limits_max_output_tokens(who))
}
