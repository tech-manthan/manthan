//! Range checks on requests, and the only path from a request's unknown fields to a backend.
//!
//! Parsing checks shapes and counts; `validate()` checks values that need no flags or plan
//! (R1-5). Plan and flag limits (`max_tokens` caps, context) stay in the gateway.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{ChatCompletionRequest, CompletionRequest, EmbeddingRequest, Stop, TextOrTokens};
use crate::ExtraFields;
use crate::error::ErrorCode;
use crate::limits::MAX_INPUTS;

/// A request field with a value Manthan does not accept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{param}: {message}")]
pub struct ValidationError {
    /// `invalid_body` or `unsupported_parameter`.
    pub code: ErrorCode,
    /// Offending field, for the error's `param`.
    pub param: String,
    /// Safe to show to the client.
    pub message: String,
}

type Check = Result<(), ValidationError>;

fn fail<T>(code: ErrorCode, param: &str, message: impl Into<String>) -> Result<T, ValidationError> {
    Err(ValidationError {
        code,
        param: param.to_owned(),
        message: message.into(),
    })
}

fn invalid<T>(param: &str, message: impl Into<String>) -> Result<T, ValidationError> {
    fail(ErrorCode::InvalidBody, param, message)
}

fn range(param: &str, value: Option<f64>, min: f64, max: f64) -> Check {
    match value {
        Some(v) if !(min..=max).contains(&v) => {
            invalid(param, format!("must be between {min} and {max}"))
        }
        _ => Ok(()),
    }
}

fn at_least_one(param: &str, value: Option<u32>) -> Check {
    match value {
        Some(0) => invalid(param, "must be at least 1"),
        _ => Ok(()),
    }
}

fn only_one(param: &str, value: Option<u32>) -> Check {
    match value {
        None | Some(1) => Ok(()),
        Some(_) => fail(
            ErrorCode::UnsupportedParameter,
            param,
            "only 1 is supported",
        ),
    }
}

fn stop(value: Option<&Stop>) -> Check {
    match value {
        Some(Stop::Many(v)) if v.len() > 4 => invalid("stop", "at most 4 stop sequences"),
        _ => Ok(()),
    }
}

fn logit_bias(value: Option<&BTreeMap<String, f64>>) -> Check {
    for (token, bias) in value.into_iter().flatten() {
        if token.parse::<u32>().is_err() {
            return invalid("logit_bias", "keys must be token ids");
        }
        range("logit_bias", Some(*bias), -100.0, 100.0)?;
    }
    Ok(())
}

impl ChatCompletionRequest {
    /// Checks every value range of `docs/specs/api.md` that needs no flag or plan.
    ///
    /// # Errors
    /// The first offending field.
    pub fn validate(&self) -> Check {
        if self.messages.is_empty() {
            return invalid("messages", "must not be empty");
        }
        at_least_one("max_completion_tokens", self.max_completion_tokens)?;
        at_least_one("max_tokens", self.max_tokens)?;
        range("temperature", self.temperature, 0.0, 2.0)?;
        range("top_p", self.top_p, 0.0, 1.0)?;
        only_one("n", self.n)?;
        stop(self.stop.as_ref())?;
        range("presence_penalty", self.presence_penalty, -2.0, 2.0)?;
        range("frequency_penalty", self.frequency_penalty, -2.0, 2.0)?;
        range("top_logprobs", self.top_logprobs.map(f64::from), 0.0, 20.0)?;
        if self.top_logprobs.is_some() && self.logprobs != Some(true) {
            return invalid("top_logprobs", "needs `logprobs: true`");
        }
        logit_bias(self.logit_bias.as_ref())
    }

    /// The unknown fields that may go to the backend. See [`backend_params`].
    ///
    /// # Errors
    /// `invalid_body` for a listed parameter with a bad value.
    pub fn backend_params(&self, allow: &[String]) -> Result<ExtraFields, ValidationError> {
        backend_params(&self.extra, allow)
    }
}

impl CompletionRequest {
    /// Checks every value range of `docs/specs/api.md` that needs no flag or plan.
    ///
    /// # Errors
    /// The first offending field.
    pub fn validate(&self) -> Check {
        if self.prompt.is_empty() {
            return invalid("prompt", "must not be empty");
        }
        if self.prompt.len() > 1 {
            return fail(
                ErrorCode::UnsupportedParameter,
                "prompt",
                "only one prompt per request is supported",
            );
        }
        at_least_one("max_tokens", self.max_tokens)?;
        range("temperature", self.temperature, 0.0, 2.0)?;
        range("top_p", self.top_p, 0.0, 1.0)?;
        only_one("n", self.n)?;
        only_one("best_of", self.best_of)?;
        stop(self.stop.as_ref())?;
        range("presence_penalty", self.presence_penalty, -2.0, 2.0)?;
        range("frequency_penalty", self.frequency_penalty, -2.0, 2.0)?;
        range("logprobs", self.logprobs.map(f64::from), 0.0, 5.0)?;
        logit_bias(self.logit_bias.as_ref())
    }

    /// The unknown fields that may go to the backend. See [`backend_params`].
    ///
    /// # Errors
    /// `invalid_body` for a listed parameter with a bad value.
    pub fn backend_params(&self, allow: &[String]) -> Result<ExtraFields, ValidationError> {
        backend_params(&self.extra, allow)
    }
}

impl EmbeddingRequest {
    /// Checks the number of inputs and `dimensions`.
    ///
    /// # Errors
    /// The first offending field.
    pub fn validate(&self) -> Check {
        let empty = match &self.input {
            TextOrTokens::Tokens(t) => t.is_empty(),
            other => other.is_empty(),
        };
        if empty || self.input.len() > MAX_INPUTS {
            return invalid("input", format!("needs 1 to {MAX_INPUTS} items"));
        }
        at_least_one("dimensions", self.dimensions)
    }
}

/// Every non-OpenAI parameter that can be forwarded at all. The flag `api.extra_params_allowlist`
/// selects from this list and can never extend it, so llama-server control parameters
/// (`n_predict`, `id_slot`, `lora`, `grammar`, `samplers`, ...) stay out (R1-2).
pub const FORWARDABLE_PARAMS: &[&str] = &[
    "top_k",
    "min_p",
    "typical_p",
    "repeat_penalty",
    "repeat_last_n",
];

/// True if `name` may appear in `api.extra_params_allowlist`.
#[must_use]
pub fn is_forwardable(name: &str) -> bool {
    FORWARDABLE_PARAMS.contains(&name)
}

/// Picks the fields named in `allow` out of `extra`, checking type and range (R1-4). Names that
/// are not in [`FORWARDABLE_PARAMS`] are ignored even when `allow` lists them.
///
/// # Errors
/// `invalid_body` naming the parameter if its value has the wrong type or range.
pub fn backend_params(
    extra: &ExtraFields,
    allow: &[String],
) -> Result<ExtraFields, ValidationError> {
    let mut out = ExtraFields::new();
    for name in FORWARDABLE_PARAMS {
        let Some(value) = extra.get(*name) else {
            continue;
        };
        if value.is_null() || !allow.iter().any(|a| a == name) {
            continue;
        }
        let (ok, expected) = match *name {
            "top_k" => (int_in(value, 1000), "an integer from 0 to 1000"),
            "repeat_last_n" => (int_in(value, 4096), "an integer from 0 to 4096"),
            "repeat_penalty" => (number_in(value, 2.0), "a number from 0 to 2"),
            _ => (number_in(value, 1.0), "a number from 0 to 1"),
        };
        if !ok {
            return invalid(name, format!("must be {expected}"));
        }
        out.insert((*name).to_owned(), value.clone());
    }
    Ok(out)
}

/// An integer literal in `0..=max`. A float, or an integer too large for 64 bits (which serde_json
/// turns into a float), is not one.
fn int_in(value: &Value, max: u64) -> bool {
    value.as_u64().is_some_and(|v| v <= max)
}

fn number_in(value: &Value, max: f64) -> bool {
    value.as_f64().is_some_and(|v| (0.0..=max).contains(&v))
}
