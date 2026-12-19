//! The OpenFeature provider over [`Flags`] (ADR-0010), so the evaluator can later be swapped for
//! another backend. Manthan's own code uses [`crate::FlagsExt`].

use std::sync::Arc;

use async_trait::async_trait;
use manthan_protocol::manthan::flags::FlagLayer;
use open_feature::provider::{FeatureProvider, ProviderMetadata, ResolutionDetails};
use open_feature::{
    EvaluationContext, EvaluationError, EvaluationErrorCode, EvaluationReason, EvaluationResult,
    FlagMetadata, StructValue, Value as OfValue,
};
use serde_json::Value;

use crate::{EvalContext, FlagError, Flags};

/// Evaluation context: `targeting_key` is the user id (`usr_…`); the custom fields `role` and
/// `plan` are text. Enum, string and duration flags resolve as strings; a list resolves as a
/// struct with the single field `items`.
pub struct OpenFeatureProvider {
    flags: Arc<dyn Flags>,
    metadata: ProviderMetadata,
}

impl OpenFeatureProvider {
    /// A provider over an evaluator.
    pub fn new(flags: Arc<dyn Flags>) -> Self {
        Self {
            flags,
            metadata: ProviderMetadata::new("manthan"),
        }
    }

    fn resolve<T>(
        &self,
        key: &str,
        ctx: &EvaluationContext,
        convert: impl Fn(&Value) -> Option<T>,
    ) -> EvaluationResult<ResolutionDetails<T>> {
        let evaluation = self.flags.evaluate(key, &context(ctx)?).map_err(|e| {
            let code = match e {
                FlagError::Unknown(_) => EvaluationErrorCode::FlagNotFound,
                FlagError::InvalidValue { .. } => EvaluationErrorCode::ParseError,
            };
            error(code, e.to_string())
        })?;
        let value = convert(&evaluation.value).ok_or_else(|| {
            let message = format!("{key} does not have the requested type");
            error(EvaluationErrorCode::TypeMismatch, message)
        })?;
        let metadata = evaluation
            .rule_id
            .map(|id| FlagMetadata::default().with_value("rule_id", id));
        Ok(ResolutionDetails {
            value,
            variant: None,
            reason: Some(match evaluation.source {
                FlagLayer::Default => EvaluationReason::Default,
                FlagLayer::Rule => EvaluationReason::TargetingMatch,
                FlagLayer::File | FlagLayer::Env | FlagLayer::Override => EvaluationReason::Static,
            }),
            flag_metadata: metadata,
        })
    }
}

fn error(code: EvaluationErrorCode, message: String) -> EvaluationError {
    EvaluationError {
        code,
        message: Some(message),
    }
}

/// A context that cannot be understood is an error: evaluating without it could pick the value
/// meant for someone else.
fn context(ctx: &EvaluationContext) -> EvaluationResult<EvalContext> {
    let bad = |what: &str| {
        let message = format!("invalid {what} in the evaluation context");
        error(EvaluationErrorCode::InvalidContext, message)
    };
    let field = |name: &str| {
        let field = ctx.custom_fields.get(name);
        field
            .map(|f| f.as_str().ok_or_else(|| bad(name)))
            .transpose()
    };
    Ok(EvalContext {
        user_id: ctx
            .targeting_key
            .as_ref()
            .map(|id| id.parse().map_err(|_| bad("targeting key")))
            .transpose()?,
        role: field("role")?
            .map(|r| serde_json::from_value(r.into()).map_err(|_| bad("role")))
            .transpose()?,
        plan: field("plan")?.map(str::to_owned),
    })
}

/// `None` for null and for numbers outside i64, which no flag type produces.
fn to_open_feature(value: &Value) -> Option<OfValue> {
    Some(match value {
        Value::Null => return None,
        Value::Bool(b) => OfValue::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => OfValue::Int(i),
            None => OfValue::Float(n.as_f64()?),
        },
        Value::String(s) => OfValue::String(s.clone()),
        Value::Array(items) => {
            OfValue::Array(items.iter().map(to_open_feature).collect::<Option<_>>()?)
        }
        Value::Object(_) => OfValue::Struct(to_struct(value)?),
    })
}

fn to_struct(value: &Value) -> Option<StructValue> {
    let mut out = StructValue::default();
    match value {
        Value::Object(fields) => {
            for (name, child) in fields {
                out.add_field(name.clone(), to_open_feature(child)?);
            }
        }
        Value::Array(_) => out.add_field("items", to_open_feature(value)?),
        _ => return None,
    }
    Some(out)
}

#[async_trait]
impl FeatureProvider for OpenFeatureProvider {
    fn metadata(&self) -> &ProviderMetadata {
        &self.metadata
    }

    async fn resolve_bool_value(
        &self,
        flag_key: &str,
        evaluation_context: &EvaluationContext,
    ) -> EvaluationResult<ResolutionDetails<bool>> {
        self.resolve(flag_key, evaluation_context, Value::as_bool)
    }

    async fn resolve_int_value(
        &self,
        flag_key: &str,
        evaluation_context: &EvaluationContext,
    ) -> EvaluationResult<ResolutionDetails<i64>> {
        self.resolve(flag_key, evaluation_context, Value::as_i64)
    }

    async fn resolve_float_value(
        &self,
        flag_key: &str,
        evaluation_context: &EvaluationContext,
    ) -> EvaluationResult<ResolutionDetails<f64>> {
        // No flag type is a float; an int must not change its type silently.
        self.resolve(flag_key, evaluation_context, |v| {
            v.as_f64().filter(|_| v.is_f64())
        })
    }

    async fn resolve_string_value(
        &self,
        flag_key: &str,
        evaluation_context: &EvaluationContext,
    ) -> EvaluationResult<ResolutionDetails<String>> {
        self.resolve(flag_key, evaluation_context, |v| {
            v.as_str().map(str::to_owned)
        })
    }

    async fn resolve_struct_value(
        &self,
        flag_key: &str,
        evaluation_context: &EvaluationContext,
    ) -> EvaluationResult<ResolutionDetails<StructValue>> {
        self.resolve(flag_key, evaluation_context, to_struct)
    }
}
