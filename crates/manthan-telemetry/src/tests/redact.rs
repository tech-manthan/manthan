use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

const JWT: &str = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ1c3JfMSJ9.c2lnbmF0dXJlLXNpZ25hdHVyZQ";
const OPAQUE: &str = "GmRhmhcxhwAzkoEqiMEg_DnyEysNkuNhszIySk9eSab";

fn clean(text: &str) -> String {
    scrub(text, Prompts::Remove).into_owned()
}

#[track_caller]
fn gone(text: &str, secret: &str) {
    assert!(text.contains(secret), "bad test input");
    let out = clean(text);
    assert!(!out.contains(secret), "{secret:?} is still in {out:?}");
    assert!(out.contains(REDACTED), "{out:?}");
}

#[track_caller]
fn kept(text: &str) {
    assert_eq!(clean(text), text);
}

#[test]
fn recognisable_tokens_go_wherever_they_are() {
    for secret in [
        "mk_live_4fQ2SENTINELabcdefghijklmnopqrstuvwxyz012345",
        "mk_test_SENTINEL",
        "mki_SENTINEL",
        JWT,
        OPAQUE,
        "sk-proj-abcdefghijklmnop1234",
    ] {
        let tail = secret
            .rsplit("mk")
            .next()
            .unwrap()
            .trim_start_matches(['_', 'i']);
        for text in [
            secret.to_owned(),
            format!("key {secret} refused"),
            format!("refused: {secret}."),
            format!("[{secret}]"),
            format!("Err({secret:?})"),
            format!("a/{secret}/b"),
            format!("é{secret}é"),
            format!("Bearer {secret}"),
            format!("x={secret}&y=1"),
        ] {
            gone(&text, tail);
        }
    }
    assert_eq!(
        clean("key mk_live_abc refused"),
        "key mk_live_<redacted> refused"
    );
}

#[test]
fn named_values_go_in_every_notation() {
    let s = "SENTINEL";
    for text in [
        format!("token={s}"),
        format!("refresh_token: {s}, next"),
        format!("{{\"refreshToken\": \"{s}\"}}"),
        format!("{{\"password\":\"a \\\" {s}\"}}"),
        format!("{{\\\"password\\\":\\\"a \\\\\\\" {s}\\\"}}"),
        format!("Login {{ email: \"a@x\", password: \"pre {s}\" }}"),
        format!("password: Some(\"x) {s}\"), b: 1"),
        format!("password=correct horse, battery {s}"),
        format!("Cookie: a=b; __Host-manthan_refresh={s}"),
        format!("set-cookie: manthan_refresh={s}; Path=/auth"),
        format!("Authorization: Basic {s}"),
        format!("(\"authorization\", \"Custom {s}\")"),
        format!("\"x-csrf-token\" => {s}"),
        format!("token = Bearer {s}"),
        format!("{{\"credentials\": {{\"a\": [\"}}\", \"{s}\"]}}}}"),
        format!("user_code={s} pending"),
        format!("invite: '{s}'"),
        format!("csrf_token=`{s}`"),
        format!("next=%2Fui%2Freset%3Ftoken%3D{s}"),
        format!("basic QWxhZGRpbjp{s}"),
    ] {
        gone(&text, s);
    }
}

#[test]
fn text_around_a_secret_stays() {
    assert_eq!(
        clean(r#"{"token":"abc","model":"m"}"#),
        r#"{"token":"<redacted>","model":"m"}"#
    );
    assert_eq!(
        clean(r#"{\"token\":\"abc\",\"model\":\"m\"}"#),
        r#"{\"token\":\"<redacted>\",\"model\":\"m\"}"#
    );
    assert_eq!(
        clean("Login { password: Some(\"x\"), ip: 1 }"),
        "Login { password: <redacted>, ip: 1 }"
    );
    assert_eq!(clean("token=abc&model=m"), "token=<redacted>&model=m");
}

#[test]
fn urls_lose_query_fragment_and_credentials() {
    for text in [
        "GET /ui/reset-password?token=SENTINEL HTTP/1.1",
        "GET /ui/x?anything=SENTINEL HTTP/1.1",
        "uri=https://manthan.test/ui/signup#invite=SENTINEL",
        "https://manthan.test/ui/device#user_code=SENTINEL",
        "postgres://manthan:SENTINEL@db:5432/manthan",
        "connect to \"redis://:SENTINEL@h\" failed",
    ] {
        gone(text, "SENTINEL");
    }
    assert_eq!(
        clean("postgres://u:p@db:5432/manthan down"),
        "postgres://<redacted>@db:5432/manthan down"
    );
    assert_eq!(
        clean("GET /ui/x?a=b HTTP/1.1"),
        "GET /ui/x?<redacted> HTTP/1.1"
    );
}

#[test]
fn keys_and_hashes_go() {
    gone(
        "bad key -----BEGIN PRIVATE KEY-----\nSENTINEL\n-----END PRIVATE KEY----- in file",
        "SENTINEL",
    );
    gone("-----BEGIN RSA PRIVATE KEY-----\nSENTINEL", "SENTINEL");
    gone("phc $argon2id$v=19$m=19456$c2FsdA$SENTINEL end", "SENTINEL");
}

#[test]
fn prompt_text_goes_unless_it_is_allowed() {
    let s = "SENTINEL";
    for text in [
        format!("prompt: tell me, now; {s}"),
        format!("{{\"messages\":[{{\"role\":\"user\",\"content\":\"a ] {s}\"}}],\"n\":1}}"),
        format!("ChatRequest {{ messages: [User {{ content: Text(\"{s}\") }}], stream: true }}"),
        format!("backend said {{\\\"content\\\": \\\"{s}\\\"}}"),
        format!("invalid type: string \"{s}\", expected a sequence at line 1"),
        format!("request body: {s}"),
    ] {
        gone(&text, s);
        assert!(scrub(&text, Prompts::Keep).contains(s), "{text}");
    }
    assert!(!scrub("prompt: mk_live_SENTINEL", Prompts::Keep).contains(s));
}

#[test]
fn ordinary_log_text_is_untouched() {
    for text in [
        "",
        "loading model=qwen3.5-4b ctx_size=8192 parallel=4",
        "req_01jfv5c8e0e0qafm6x9v3s2d1k usr_01jfv5c8e0e0qafm6x9v3s2d1k",
        "listening on http://127.0.0.1:8080/ui and [::1]:9464",
        "sha256 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "prompt_tokens=12 completion_tokens: 9 max_tokens=3",
        "Meta-Llama-3.1-8B-Instruct-abliterated-long-name-UD-Q4_K_M.gguf",
        "missing credentials",
        "code=invalid_refresh_token",
        "manthan_auth::token::issue failed",
        "really? yes/no? maybe",
        "flag auth.password.min_length = 12",
        "api_key_id=key_01jfv5c8e0e0qafm6x9v3s2d1k",
        r#"{"prompt": null, "completion": 12}"#,
        "basic understanding",
        "ünïcode — テキスト 🙂",
    ] {
        kept(text);
    }
}

#[test]
fn scrubbing_twice_changes_nothing_more() {
    for text in [
        "token=abc&model=m",
        "GET /a?b=c HTTP/1.1",
        "mk_live_abc Bearer xyz",
        "Login { password: Some(\"x\"), ip: 1 }",
        "postgres://u:p@h/d",
    ] {
        let once = clean(text);
        assert_eq!(clean(&once), once);
    }
}

#[test]
fn cut_off_and_odd_input_neither_panics_nor_leaks() {
    let text = r#"{"password":"a\\\"SENTINEL é","messages":[{"content":"é}"}],"u":"x://é:p@h/?q=é"} token=é 'prompt': Some("#;
    for (cut, _) in text.char_indices() {
        let _ = clean(&text[cut..]);
        assert!(!clean(&text[..cut]).contains("SENTINEL"));
    }
}

#[test]
fn fields_are_judged_by_name() {
    let field = |name, value| super::field(name, value, Prompts::Remove);
    for name in [
        "password",
        "new_password",
        "http.request.header.authorization",
        "accessToken",
        "x-api-key",
        "device_code",
        "prompt",
        "gen_ai.prompt",
        "url.query",
    ] {
        assert_eq!(field(name, json!("hunter2")), json!(REDACTED), "{name}");
        assert_eq!(field(name, json!(["hunter2"])), json!(REDACTED), "{name}");
    }
    assert_eq!(field("otp", json!(123_456)), json!(REDACTED));
    assert_eq!(field("completion", json!(12)), json!(12));
    assert_eq!(field("password_changed", json!(true)), json!(true));
    assert_eq!(field("api_key_id", json!("key_1")), json!("key_1"));
    assert_eq!(
        field(
            "details",
            json!({"old": {"token": "x"}, "new": ["mki_abc", 1]})
        ),
        json!({"old": {"token": REDACTED}, "new": ["mki_<redacted>", 1]})
    );
}
