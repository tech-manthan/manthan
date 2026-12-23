//! Conversions behind the typed accessors: evaluate, convert, else fall back to the default.

use std::time::Duration;

use manthan_config::duration::parse_duration;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{EvalContext, Flags, definition};

/// Evaluates `key` and converts it; on any failure converts the declared default instead.
fn read<F: Flags + ?Sized, T>(
    flags: &F,
    key: &str,
    ctx: &EvalContext,
    convert: impl Fn(&Value) -> Option<T>,
) -> Option<T> {
    flags
        .evaluate(key, ctx)
        .ok()
        .and_then(|e| convert(&e.value))
        .or_else(|| {
            tracing::error!(
                flag = key,
                "flag evaluation failed; using the declared default"
            );
            let default = serde_json::from_str(definition(key)?.default_json).ok()?;
            convert(&default)
        })
}

/// `models.<name>.enabled` and `allowed_plans`: a model the flags do not know (or a value that does
/// not convert) is off for everyone, rather than on with the template default.
pub fn model_truth<F: Flags + ?Sized>(flags: &F, key: &str, ctx: &EvalContext) -> bool {
    let value = flags.evaluate(key, ctx).ok().map(|e| e.value);
    value.and_then(|v| v.as_bool()).unwrap_or(false)
}

/// As [`model_truth`]: no plans.
pub fn model_list<F: Flags + ?Sized>(flags: &F, key: &str, ctx: &EvalContext) -> Vec<String> {
    let value = flags.evaluate(key, ctx).ok().map(|e| e.value);
    value
        .and_then(|v| Vec::<String>::deserialize(v).ok())
        .unwrap_or_default()
}

pub fn truth<F: Flags + ?Sized>(flags: &F, key: &str, ctx: &EvalContext) -> bool {
    read(flags, key, ctx, Value::as_bool).unwrap_or_default()
}

pub fn number<F: Flags + ?Sized>(flags: &F, key: &str, ctx: &EvalContext) -> u32 {
    read(flags, key, ctx, |v| {
        v.as_u64().and_then(|n| u32::try_from(n).ok())
    })
    .unwrap_or_default()
}

/// An int flag that may not fit `u32` (byte counts).
pub fn big_number<F: Flags + ?Sized>(flags: &F, key: &str, ctx: &EvalContext) -> u64 {
    read(flags, key, ctx, Value::as_u64).unwrap_or_default()
}

pub fn duration<F: Flags + ?Sized>(flags: &F, key: &str, ctx: &EvalContext) -> Duration {
    read(flags, key, ctx, |v| {
        v.as_str().and_then(|s| parse_duration(s).ok())
    })
    .unwrap_or_default()
}

pub fn text<F: Flags + ?Sized>(flags: &F, key: &str, ctx: &EvalContext) -> String {
    read(flags, key, ctx, |v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

pub fn list<F: Flags + ?Sized>(flags: &F, key: &str, ctx: &EvalContext) -> Vec<String> {
    parsed_or(flags, key, ctx, Vec::new)
}

/// Enum flags. The catalogue test proves every default parses, so the panic is unreachable.
pub fn parsed<F: Flags + ?Sized, T: DeserializeOwned>(
    flags: &F,
    key: &str,
    ctx: &EvalContext,
) -> T {
    parsed_or(flags, key, ctx, || {
        unreachable!("the default of {key} matches its type")
    })
}

fn parsed_or<F: Flags + ?Sized, T: DeserializeOwned>(
    flags: &F,
    key: &str,
    ctx: &EvalContext,
    otherwise: impl FnOnce() -> T,
) -> T {
    read(flags, key, ctx, |v| T::deserialize(v).ok()).unwrap_or_else(otherwise)
}
