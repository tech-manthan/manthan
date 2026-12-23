//! Types shared by several OpenAI endpoints.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::limits::{MAX_INPUTS, MAX_LOGIT_BIAS, MAX_STOP, MAX_TOKEN_IDS};
use crate::{ExtraFields, bounded};

open_enum! {
    /// Why generation stopped.
    pub enum FinishReason {
        /// Natural stop or stop sequence.
        Stop => "stop",
        /// `max_tokens` or context reached.
        Length => "length",
        /// The model called tools.
        ToolCalls => "tool_calls",
        /// Content filtered.
        ContentFilter => "content_filter",
        /// Deprecated function call.
        FunctionCall => "function_call",
    }
}

/// `stop`: one string or a list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(untagged)]
pub enum Stop {
    /// A single stop sequence.
    One(String),
    /// Several stop sequences.
    Many(Vec<String>),
}

impl<'de> Deserialize<'de> for Stop {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Stop;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string or a list of strings")
            }
            fn visit_str<E>(self, v: &str) -> Result<Stop, E> {
                Ok(Stop::One(v.to_owned()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Stop, A::Error> {
                bounded::collect::<_, _, MAX_STOP>(seq).map(Stop::Many)
            }
        }
        d.deserialize_any(V)
    }
}

/// `deserialize_with` for `logit_bias`, bounded by [`MAX_LOGIT_BIAS`].
pub(super) fn logit_bias<'de, D>(d: D) -> Result<Option<BTreeMap<String, f64>>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Bias(BTreeMap<String, f64>);
    impl<'de> Deserialize<'de> for Bias {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Bias;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("a map from token id to bias")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Bias, A::Error> {
                    let mut bias = BTreeMap::new();
                    while let Some((token, value)) = map.next_entry()? {
                        if bias.len() == MAX_LOGIT_BIAS {
                            return Err(bounded::too_many("logit_bias entries", MAX_LOGIT_BIAS));
                        }
                        bias.insert(token, value);
                    }
                    Ok(Bias(bias))
                }
            }
            d.deserialize_map(V)
        }
    }
    Option::<Bias>::deserialize(d).map(|b| b.map(|b| b.0))
}

/// `stream_options`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StreamOptions {
    /// Send a final chunk with `usage`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_usage: Option<bool>,
}

/// Token usage of a completion.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Usage {
    /// Tokens in the prompt.
    pub prompt_tokens: u64,
    /// Tokens generated.
    #[serde(default)]
    pub completion_tokens: u64,
    /// Sum of both.
    pub total_tokens: u64,
    /// Prompt breakdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens_details: Option<PromptTokensDetails>,
    /// Completion breakdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens_details: Option<CompletionTokensDetails>,
    /// Unknown fields.
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub extra: ExtraFields,
}

/// `usage.prompt_tokens_details`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PromptTokensDetails {
    /// Prompt tokens served from the prefix cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<u64>,
    /// Audio input tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_tokens: Option<u64>,
    /// Unknown fields.
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub extra: ExtraFields,
}

/// `usage.completion_tokens_details`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CompletionTokensDetails {
    /// Tokens spent on reasoning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// Audio output tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_tokens: Option<u64>,
    /// Predicted-output tokens accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_prediction_tokens: Option<u64>,
    /// Predicted-output tokens rejected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_prediction_tokens: Option<u64>,
    /// Unknown fields.
    #[serde(flatten)]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub extra: ExtraFields,
}

/// Text or tokens input (`prompt` for completions, `input` for embeddings).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(untagged)]
pub enum TextOrTokens {
    /// One string.
    Text(String),
    /// Several strings.
    Texts(Vec<String>),
    /// One token-id sequence.
    Tokens(Vec<u32>),
    /// Several token-id sequences.
    TokenBatches(Vec<Vec<u32>>),
}

impl<'de> Deserialize<'de> for TextOrTokens {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut tokens_left = MAX_TOKEN_IDS;
        d.deserialize_any(InputVisitor(&mut tokens_left))
    }
}

/// Reads the whole input (and, through [`InputItem`], each item). The first item decides the
/// kind; a different kind later is an error, so nothing is buffered.
struct InputVisitor<'a>(&'a mut usize);

/// One array item: a string, a token id, or a token-id sequence.
enum InputItem {
    Text(String),
    Token(u32),
    Batch(Vec<u32>),
}

impl<'de> Visitor<'de> for InputVisitor<'_> {
    type Value = TextOrTokens;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string, strings, token ids, or lists of token ids (not mixed)")
    }

    fn visit_str<E>(self, v: &str) -> Result<TextOrTokens, E> {
        Ok(TextOrTokens::Text(v.to_owned()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<TextOrTokens, A::Error> {
        let mut out: Option<TextOrTokens> = None;
        while let Some(item) = seq.next_element_seed(ItemSeed(&mut *self.0))? {
            match (out.as_mut(), item) {
                (None, InputItem::Text(t)) => out = Some(TextOrTokens::Texts(vec![t])),
                (None, InputItem::Token(t)) => out = Some(TextOrTokens::Tokens(vec![t])),
                (None, InputItem::Batch(b)) => out = Some(TextOrTokens::TokenBatches(vec![b])),
                (Some(TextOrTokens::Texts(v)), InputItem::Text(t)) if v.len() < MAX_INPUTS => {
                    v.push(t);
                }
                (Some(TextOrTokens::TokenBatches(v)), InputItem::Batch(b))
                    if v.len() < MAX_INPUTS =>
                {
                    v.push(b);
                }
                (Some(TextOrTokens::Tokens(v)), InputItem::Token(t)) => v.push(t),
                (Some(TextOrTokens::Texts(_)), InputItem::Text(_))
                | (Some(TextOrTokens::TokenBatches(_)), InputItem::Batch(_)) => {
                    return Err(bounded::too_many("inputs", MAX_INPUTS));
                }
                _ => return Err(A::Error::custom("input items must all have the same type")),
            }
        }
        Ok(out.unwrap_or(TextOrTokens::Texts(Vec::new())))
    }
}

struct ItemSeed<'a>(&'a mut usize);

impl ItemSeed<'_> {
    fn token<E: Error>(&mut self, v: u64) -> Result<u32, E> {
        *self.0 = self
            .0
            .checked_sub(1)
            .ok_or_else(|| bounded::too_many("token ids", MAX_TOKEN_IDS))?;
        u32::try_from(v).map_err(|_| E::custom("token id out of range"))
    }
}

impl<'de> DeserializeSeed<'de> for ItemSeed<'_> {
    type Value = InputItem;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<InputItem, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ItemSeed<'_> {
    type Value = InputItem;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string, a token id, or a list of token ids")
    }

    fn visit_str<E>(self, v: &str) -> Result<InputItem, E> {
        Ok(InputItem::Text(v.to_owned()))
    }

    fn visit_u64<E: Error>(mut self, v: u64) -> Result<InputItem, E> {
        self.token(v).map(InputItem::Token)
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<InputItem, A::Error> {
        let mut batch = Vec::new();
        while let Some(v) = seq.next_element::<u64>()? {
            batch.push(self.token(v)?);
        }
        Ok(InputItem::Batch(batch))
    }
}

impl TextOrTokens {
    /// Number of separate inputs (1 for a single string or token sequence).
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Text(_) | Self::Tokens(_) => 1,
            Self::Texts(v) => v.len(),
            Self::TokenBatches(v) => v.len(),
        }
    }

    /// True if there are no inputs.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Deserializes a field that may be absent (`None`, via `#[serde(default)]`), `null`
/// (`Some(None)`) or a value (`Some(Some(v))`).
///
/// # Errors
/// Propagates the inner deserialization error.
pub fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}
