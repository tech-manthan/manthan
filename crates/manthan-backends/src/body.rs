//! Upstream request bodies, built from typed fields (`docs/specs/config.md` § Backend request
//! body). The client's JSON is never forwarded.

use manthan_protocol::ExtraFields;
use manthan_protocol::openai::{
    ChatCompletionRequest, CompletionRequest, EmbeddingRequest, FORWARDABLE_PARAMS, backend_params,
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use crate::BackendError;

/// What the gateway decides, whatever the request says.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Owned<'a> {
    pub model: &'a str,
    /// Used when the request has no `max_tokens`, and as a ceiling when it has.
    pub max_tokens: u32,
    pub stream: bool,
    /// Adds llama-server's own limits.
    pub llama: Option<Instant>,
}

pub(crate) fn chat(req: &ChatCompletionRequest, owned: &Owned) -> Result<Value, BackendError> {
    generation(req, req.effective_max_tokens(), &req.extra, owned)
}

pub(crate) fn completion(req: &CompletionRequest, owned: &Owned) -> Result<Value, BackendError> {
    generation(req, req.max_tokens, &req.extra, owned)
}

pub(crate) fn embedding(req: &EmbeddingRequest, model: &str) -> Result<Value, BackendError> {
    let mut body = typed(req)?;
    body.insert("model".into(), model.into());
    Ok(body.into())
}

fn generation(
    req: &impl Serialize,
    max_tokens: Option<u32>,
    extra: &ExtraFields,
    owned: &Owned,
) -> Result<Value, BackendError> {
    let mut body = typed(req)?;
    // The gateway already filtered `extra`; filter again so that a mistake there cannot reach
    // llama-server's control parameters.
    let all: Vec<String> = FORWARDABLE_PARAMS.iter().map(|p| (*p).to_owned()).collect();
    let params = backend_params(extra, &all).map_err(|e| BackendError::BadRequest {
        code: e.code,
        message: e.message,
        param: Some(e.param),
    })?;
    body.extend(params);
    body.remove("max_completion_tokens");
    let max_tokens = max_tokens.map_or(owned.max_tokens, |n| n.min(owned.max_tokens));
    body.insert("model".into(), owned.model.into());
    body.insert("max_tokens".into(), max_tokens.into());
    body.insert("stream".into(), owned.stream.into());
    if !owned.stream {
        body.remove("stream_options");
    }
    if let Some(deadline) = owned.llama {
        let left = deadline.saturating_duration_since(Instant::now());
        let left = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
        // 0 would mean "no limit".
        let left = left.clamp(1, i32::MAX.unsigned_abs().into());
        body.insert("n_predict".into(), max_tokens.into());
        body.insert("ignore_eos".into(), json!(false));
        body.insert("n_keep".into(), json!(0));
        body.insert("t_max_predict_ms".into(), left.into());
    }
    Ok(body.into())
}

/// The typed fields. `user` identifies a person to nobody upstream, so it stays here.
fn typed(req: &impl Serialize) -> Result<Map<String, Value>, BackendError> {
    let Ok(Value::Object(mut body)) = serde_json::to_value(req) else {
        return Err(BackendError::BadRequest {
            code: manthan_protocol::error::ErrorCode::InvalidBody,
            message: "the request could not be encoded".to_owned(),
            param: None,
        });
    };
    body.remove("user");
    Ok(body)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn owned(llama: bool) -> Owned<'static> {
        Owned {
            model: "real",
            max_tokens: 100,
            stream: true,
            llama: llama.then(|| Instant::now() + Duration::from_secs(60)),
        }
    }

    /// The red-team attack body.
    fn attack(extra: &Value) -> Value {
        let mut body = json!({
            "model": "x", "prompt": "p", "n_predict": -1, "ignore_eos": true, "n_keep": 1 << 30,
            "id_slot": 0, "slot_id": 1, "t_max_predict_ms": -1, "n_probs": 50, "lora": [],
            "grammar": "root ::= x", "samplers": [], "cache_prompt": false, "user": "u",
            "chat_template_kwargs": {}, "top_k": 5, "stream": false,
        });
        let fields = extra.as_object().unwrap().clone();
        body.as_object_mut().unwrap().extend(fields);
        body
    }

    #[test]
    fn backend_body_has_gateway_owned_limits() {
        let mut chat_body = attack(&json!({"max_completion_tokens": 5000, "max_tokens": 7}));
        chat_body.as_object_mut().unwrap().remove("prompt");
        chat_body["messages"] = json!([{"role": "user", "content": "hi", "id_slot": 1}]);
        let req: ChatCompletionRequest = serde_json::from_value(chat_body).unwrap();
        let chat_body = chat(&req, &owned(true)).unwrap();
        let req = attack(&json!({"max_tokens": 9}));
        let req: CompletionRequest = serde_json::from_value(req).unwrap();
        let text_body = completion(&req, &owned(true)).unwrap();

        for (body, tokens) in [(&chat_body, 100), (&text_body, 9)] {
            assert_eq!(body["max_tokens"], tokens);
            assert_eq!(body["n_predict"], tokens);
            assert_eq!(body["ignore_eos"], false);
            assert_eq!(body["n_keep"], 0);
            assert_eq!(body["model"], "real");
            assert_eq!(body["stream"], true);
            assert_eq!(body["top_k"], 5);
            let left = body["t_max_predict_ms"].as_u64().unwrap();
            assert!((1..=60_000).contains(&left), "{left}");
            for key in [
                "id_slot",
                "slot_id",
                "n_probs",
                "lora",
                "grammar",
                "samplers",
                "cache_prompt",
                "chat_template_kwargs",
                "user",
                "max_completion_tokens",
            ] {
                assert!(body.get(key).is_none(), "{key} in {body}");
            }
        }
        assert!(!chat_body["messages"].to_string().contains("id_slot"));
    }

    #[test]
    fn a_request_without_max_tokens_gets_the_cap_and_remote_bodies_stay_plain() {
        let req = json!({"model": "x", "messages": [{"role": "user", "content": "hi"}]});
        let req: ChatCompletionRequest = serde_json::from_value(req).unwrap();
        let mut plain = owned(false);
        plain.stream = false;
        let expected = json!({
            "model": "real", "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 100, "stream": false,
        });
        assert_eq!(chat(&req, &plain).unwrap(), expected);

        let mut late = owned(true);
        late.llama = Some(Instant::now());
        assert_eq!(chat(&req, &late).unwrap()["t_max_predict_ms"], 1);
    }

    /// Thinking models: `reasoning_effort` reaches the engine; `chat_template_kwargs` never does.
    #[test]
    fn reasoning_effort_is_forwarded() {
        let req: ChatCompletionRequest = serde_json::from_value(json!({
            "model": "x", "messages": [{"role": "user", "content": "hi"}],
            "reasoning_effort": "low", "chat_template_kwargs": {"enable_thinking": false},
        }))
        .unwrap();
        let body = chat(&req, &owned(false)).unwrap();
        assert_eq!(body["reasoning_effort"], "low");
        assert!(body.get("chat_template_kwargs").is_none());
    }
}
