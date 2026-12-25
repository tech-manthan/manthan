//! Regression tests for the protocol attacks of the first red-team review: parsing memory,
//! smuggled backend parameters, SSE framing, type and range checks, and ids.

use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{IdParseError, UserId};
use manthan_protocol::limits;
use manthan_protocol::openai::{
    ChatCompletionRequest, CompletionRequest, EmbeddingRequest, FORWARDABLE_PARAMS, is_forwardable,
};
use manthan_protocol::sse::{SseFrame, parse_sse};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn parse<T: DeserializeOwned>(v: &Value) -> Result<T, String> {
    serde_json::from_str(&v.to_string()).map_err(|e| e.to_string())
}

fn chat(extra: Value) -> ChatCompletionRequest {
    let mut body = json!({"model":"m","messages":[{"role":"user","content":"hi"}]});
    let Value::Object(extra) = extra else {
        panic!("object")
    };
    body.as_object_mut().unwrap().extend(extra);
    parse(&body).unwrap()
}

// --- parsing memory is bounded by counts, not only by body size ------------------------

/// Threat: T-DOS-01
#[test]
fn request_count_limits_are_enforced_while_parsing() {
    let msg = json!({"role":"user","content":"x"});
    let many = |n: usize, v: &Value| Value::Array(vec![v.clone(); n]);
    let reject = |v: Value, what: &str| {
        let err = parse::<ChatCompletionRequest>(&v).expect_err(what);
        assert!(err.contains("too many"), "{what}: {err}");
    };
    reject(
        json!({"model":"m","messages": many(limits::MAX_MESSAGES + 1, &msg)}),
        "messages",
    );
    let part = json!({"type":"text","text":"x"});
    reject(
        json!({"model":"m","messages":[{"role":"user","content": many(limits::MAX_CONTENT_PARTS + 1, &part)}]}),
        "parts",
    );
    let mut body = json!({"model":"m","messages":[msg]});
    for i in 0..=limits::MAX_EXTRA_FIELDS {
        body[format!("x{i}")] = json!(1);
    }
    reject(body, "extra fields");
    reject(
        json!({"model":"m","messages":[],"x": many(limits::MAX_FREE_FORM_VALUES + 1, &json!(0))}),
        "free-form values in extra",
    );
    let half = many(limits::MAX_FREE_FORM_VALUES / 2 + 1, &json!(0));
    let tool = json!({"type":"function","function":{"name":"f","parameters":{"enum":half}}});
    reject(
        json!({"model":"m","messages":[],"tools":[tool, tool]}),
        "the free-form budget is shared by the whole request",
    );
    // The budget is per request, not per thread: the next request starts afresh.
    parse::<ChatCompletionRequest>(&json!({"model":"m","messages":[],"tools":[tool]})).unwrap();
    parse::<ChatCompletionRequest>(&json!({"model":"m","messages":[],"tools":[tool]})).unwrap();
}

/// Threat: T-DOS-01. These shapes were buffered whole by untagged/tagged enums before.
#[test]
fn wrong_shapes_fail_at_the_first_element() {
    for field in ["stop", "tool_choice", "response_format", "tools"] {
        let body = format!(r#"{{"model":"m","messages":[],"{field}":[0,"#);
        let err = serde_json::from_str::<ChatCompletionRequest>(&body).unwrap_err();
        assert!(err.is_data(), "{field} read past the bad element: {err}");
    }
    let parts = r#"{"model":"m","messages":[{"role":"user","content":[0,"#;
    assert!(
        serde_json::from_str::<ChatCompletionRequest>(parts)
            .unwrap_err()
            .is_data()
    );
    let mixed = r#"{"model":"m","input":[[0,"a","#;
    assert!(
        serde_json::from_str::<EmbeddingRequest>(mixed)
            .unwrap_err()
            .is_data()
    );
}

/// Threat: T-DOS-01
#[test]
fn token_batches_are_bounded() {
    let batches = json!({"model":"m","input": vec![vec![1]; limits::MAX_INPUTS + 1]});
    assert!(
        parse::<EmbeddingRequest>(&batches)
            .unwrap_err()
            .contains("too many")
    );
    let half = vec![1u32; limits::MAX_TOKEN_IDS / 2 + 1];
    let total = json!({"model":"m","input":[half, half]});
    assert!(
        parse::<EmbeddingRequest>(&total)
            .unwrap_err()
            .contains("too many")
    );
}

// --- backend control parameters cannot be smuggled --------------------------------------

/// Threat: T-SIDE-08
#[test]
fn unknown_request_fields_never_reach_the_backend_body() {
    let control = json!({
        "n_predict":-1,"id_slot":0,"cache_prompt":true,"grammar":"root ::= .*","t_max_predict_ms":0,
        "lora":[{"id":0,"scale":5}],"n_probs":100,"samplers":["temperature"],"ignore_eos":true,
        "chat_template_kwargs":{"enable_thinking":true},"Max_Tokens":99999
    });
    let req = chat(control.clone());
    assert_eq!(req.extra.len(), 11, "still parsed, so it can be logged");
    let wire = serde_json::to_value(&req).unwrap();
    let keys: Vec<&String> = wire.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["messages", "model"]);

    let all: Vec<String> = control.as_object().unwrap().keys().cloned().collect();
    assert!(
        req.backend_params(&all).unwrap().is_empty(),
        "control parameters stay out even when somebody allow-lists them"
    );
    for key in &all {
        assert!(!is_forwardable(key), "{key}");
    }
}

/// Threat: T-SIDE-08
#[test]
fn unknown_nested_fields_are_stripped() {
    let req: ChatCompletionRequest = parse(&json!({
        "model":"m",
        "messages":[
            {"role":"user","evil":1,"content":[{"type":"text","text":"a","evil":1},
                {"type":"image_url","image_url":{"url":"data:,","evil":1}}]},
            {"role":"assistant","evil":1,"tool_calls":[{"id":"c","type":"function","evil":1,
                "function":{"name":"f","arguments":"{}","evil":1}}]},
            {"role":"tool","tool_call_id":"c","content":"x","evil":1}],
        "tools":[{"type":"function","evil":1,"function":{"name":"f","evil":1}}],
        "stream_options":{"include_usage":true,"evil":1},
        "response_format":{"type":"json_schema","evil":1,"json_schema":{"name":"s","evil":1}}
    }))
    .unwrap();
    let wire = serde_json::to_string(&req).unwrap();
    assert!(!wire.contains("evil"), "{wire}");
}

#[test]
fn duplicate_keys_are_rejected() {
    for body in [
        r#"{"model":"a","model":"b","messages":[]}"#,
        r#"{"model":"a","messages":[],"top_k":1,"top_k":2}"#,
        r#"{"model":"a","messages":[{"role":"user","role":"system","content":"x"}]}"#,
        r#"{"model":"a","messages":[{"role":"user","content":[{"type":"text","text":"a","text":"b"}]}]}"#,
    ] {
        let err = serde_json::from_str::<ChatCompletionRequest>(body).unwrap_err();
        assert!(err.to_string().contains("duplicate field"), "{body}: {err}");
    }
}

// --- allow-listed parameters are type and range checked ---------------------------------

/// Threat: T-SIDE-08
#[test]
fn forwarded_params_are_validated() {
    let allow: Vec<String> = FORWARDABLE_PARAMS.iter().map(|s| (*s).to_owned()).collect();
    let ok = chat(json!({"top_k":40,"min_p":0.05,"repeat_penalty":1.1}));
    assert_eq!(
        Value::Object(ok.backend_params(&allow).unwrap()),
        json!({"top_k":40,"min_p":0.05,"repeat_penalty":1.1})
    );
    assert_eq!(
        ok.backend_params(&["min_p".to_owned()]).unwrap().len(),
        1,
        "only listed names"
    );
    // Parsed from text: 2^64 does not fit an integer and would become 1.8446744073709552e19.
    for (key, raw) in [
        ("top_k", "18446744073709551616"),
        ("top_k", "1.5"),
        ("top_k", "-1"),
        ("top_k", "\"40\""),
        ("top_k", "[40]"),
        ("min_p", "1.01"),
        ("repeat_penalty", "1e300"),
        ("repeat_last_n", "-1"),
    ] {
        let body = format!(r#"{{"model":"m","messages":[],"{key}":{raw}}}"#);
        let req: ChatCompletionRequest = serde_json::from_str(&body).unwrap();
        let err = req.backend_params(&allow).expect_err(&body);
        assert_eq!(err.code, ErrorCode::InvalidBody);
        assert_eq!(err.param, key);
    }
}

// --- range checks -----------------------------------------------------------------------

#[test]
fn chat_validate_reports_the_parameter() {
    chat(
        json!({"temperature":2,"top_p":1,"n":1,"logprobs":true,"top_logprobs":20,
        "logit_bias":{"42":-100},"stop":["a","b","c","d"],"max_tokens":1}),
    )
    .validate()
    .unwrap();
    for (extra, param) in [
        (json!({"top_logprobs":255,"logprobs":true}), "top_logprobs"),
        (json!({"top_logprobs":2}), "top_logprobs"),
        (json!({"logit_bias":{"1":1e308}}), "logit_bias"),
        (json!({"logit_bias":{"abc":1}}), "logit_bias"),
        (json!({"logit_bias":{"-1":1}}), "logit_bias"),
        (json!({"temperature":2.1}), "temperature"),
        (json!({"top_p":-0.1}), "top_p"),
        (json!({"presence_penalty":3}), "presence_penalty"),
        (json!({"frequency_penalty":-3}), "frequency_penalty"),
        (json!({"max_tokens":0}), "max_tokens"),
        (json!({"max_completion_tokens":0}), "max_completion_tokens"),
        (json!({"stop":["1","2","3","4","5"]}), "stop"),
        (json!({"messages":[]}), "messages"),
    ] {
        let err = chat(extra.clone()).validate().expect_err(param);
        assert_eq!(
            (err.code, err.param.as_str()),
            (ErrorCode::InvalidBody, param),
            "{extra}"
        );
    }
    let err = chat(json!({"n":2})).validate().unwrap_err();
    assert_eq!(
        (err.code, err.param.as_str()),
        (ErrorCode::UnsupportedParameter, "n")
    );
}

#[test]
fn completion_and_embedding_validate() {
    let completion = |extra: Value| {
        let mut body = json!({"model":"m","prompt":"x"});
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        parse::<CompletionRequest>(&body).unwrap().validate()
    };
    completion(json!({"logprobs":5,"best_of":1})).unwrap();
    for (extra, code, param) in [
        (json!({"logprobs":6}), ErrorCode::InvalidBody, "logprobs"),
        (
            json!({"best_of":2}),
            ErrorCode::UnsupportedParameter,
            "best_of",
        ),
        (json!({"n":0}), ErrorCode::UnsupportedParameter, "n"),
        (
            json!({"prompt":["a","b"]}),
            ErrorCode::UnsupportedParameter,
            "prompt",
        ),
        (json!({"prompt":[]}), ErrorCode::InvalidBody, "prompt"),
    ] {
        let err = completion(extra).unwrap_err();
        assert_eq!((err.code, err.param.as_str()), (code, param));
    }
    let embed = |v: Value| parse::<EmbeddingRequest>(&v).unwrap().validate();
    embed(json!({"model":"m","input":["a","b"]})).unwrap();
    assert_eq!(
        embed(json!({"model":"m","input":[]})).unwrap_err().param,
        "input"
    );
    let err = embed(json!({"model":"m","input":"a","dimensions":0})).unwrap_err();
    assert_eq!(err.param, "dimensions");
}

// --- SSE framing ------------------------------------------------------------------------

/// Threat: T-SIDE-06
#[test]
fn sse_comment_with_line_break_is_rejected() {
    for text in ["a\n\ndata: {}", "a\rdata: {}", "a\r\n"] {
        assert!(
            SseFrame::Comment(text.into()).to_wire().is_err(),
            "{text:?}"
        );
    }
}

/// Threat: T-SIDE-06
#[test]
fn sse_multi_line_data_stays_one_event() {
    for data in [
        "{\"a\":\n1}",
        "{\"a\":\r\n1}",
        "{\"a\":\r1}",
        "x\n\ndata: y",
    ] {
        let wire = SseFrame::Data(data.into()).to_wire().unwrap();
        assert!(!wire.contains('\r'));
        let expected = data.replace("\r\n", "\n").replace('\r', "\n");
        assert_eq!(parse_sse(&wire), [SseFrame::Data(expected)], "{wire:?}");
    }
}

/// Threat: T-SIDE-06
#[test]
fn sse_parser_sees_what_a_browser_sees() {
    assert_eq!(
        parse_sse(": ping\rdata: {\"x\":1}\r\r\u{feff}"),
        [
            SseFrame::Comment("ping".into()),
            SseFrame::Data("{\"x\":1}".into())
        ]
    );
    assert_eq!(
        parse_sse("\u{feff}data: 1\r\ndata: 2\r\n\r\ndata: 3\n\r\n"),
        [SseFrame::Data("1\n2".into()), SseFrame::Data("3".into())]
    );
}

// --- only v7 UUIDs are ids --------------------------------------------------------------

#[test]
fn public_ids_must_be_uuid_v7() {
    for id in [
        "usr_00000000000000000000000000", // nil
        "usr_7zzzzzzzzzzzzzzzzzzzzzzzzz", // max
        "usr_00000000000000000000000001",
    ] {
        assert_eq!(id.parse::<UserId>(), Err(IdParseError::Malformed), "{id}");
    }
    let id = UserId::new_v7();
    assert_eq!(id.to_string().parse::<UserId>(), Ok(id));
}

// --- Secrets in request and response types never appear in `Debug` ---------------------------

#[test]
fn request_types_redact_secrets_in_debug() {
    use manthan_protocol::manthan::auth::{LoginRequest, RefreshRequest};
    let login = json!({"email": "a@b.c", "password": "hunter2-secret"});
    let login: LoginRequest = serde_json::from_value(login).unwrap();
    let text = format!("{login:?}");
    assert!(text.contains("a@b.c"), "{text}");
    assert!(text.contains("password: <redacted>"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    let refresh = json!({"refresh_token": "refresh-secret"});
    let refresh: RefreshRequest = serde_json::from_value(refresh).unwrap();
    let text = format!("{refresh:#?}");
    assert!(!text.contains("refresh-secret"), "{text}");
}
