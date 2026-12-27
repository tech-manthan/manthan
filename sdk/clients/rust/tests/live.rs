//! The Rust client against a real server (started by `sdk/clients/tests/live.py`).
//! Does nothing unless `MANTHANSDK_LIVE_BASE_URL` is set.

use std::time::Duration;

use futures::StreamExt as _;
use manthan_client::types::manthan::flags::SetOverrideRequest;
use manthan_client::types::openai::chat::ChatCompletionRequest;
use manthan_client::types::openai::completions::CompletionRequest;
use manthan_client::types::openai::embeddings::EmbeddingRequest;
use manthan_client::{Client, ErrorKind};
use serde_json::{Value, json};

struct Live {
    base: String,
    model: String,
    embed: String,
    key: Client,
    user_email: String,
    user_password: String,
    admin_email: String,
    admin_password: String,
}

fn live() -> Option<Live> {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let base = var("MANTHANSDK_LIVE_BASE_URL");
    if base.is_empty() {
        eprintln!("no live server: run sdk/clients/tests/live.py");
        return None;
    }
    let key = Client::builder()
        .base_url(format!("{base}/v1"))
        .api_key(var("MANTHANSDK_LIVE_API_KEY"))
        .timeout(Duration::from_secs(120))
        .build()
        .expect("client");
    Some(Live {
        base,
        model: var("MANTHANSDK_LIVE_MODEL"),
        embed: var("MANTHANSDK_LIVE_EMBED_MODEL"),
        key,
        user_email: var("MANTHANSDK_LIVE_USER_EMAIL"),
        user_password: var("MANTHANSDK_LIVE_USER_PASSWORD"),
        admin_email: var("MANTHANSDK_LIVE_ADMIN_EMAIL"),
        admin_password: var("MANTHANSDK_LIVE_ADMIN_PASSWORD"),
    })
}

impl Live {
    async fn session(&self, email: &str, password: &str) -> Client {
        let c = Client::builder()
            .base_url(&self.base)
            .build()
            .expect("client");
        c.auth().login(email, password).await.expect("login");
        c
    }
}

fn chat(model: &str, extra: &Value) -> ChatCompletionRequest {
    let mut body = json!({"model": model, "max_tokens": 16,
                          "messages": [{"role": "user", "content": "Say hello in one word."}]});
    for (k, v) in extra.as_object().into_iter().flatten() {
        body[k] = v.clone();
    }
    serde_json::from_value(body).expect("request")
}

#[tokio::test]
async fn openai_shaped_calls() {
    let Some(l) = live() else { return };
    let models = l.key.models().list().await.unwrap();
    assert!(models.data.iter().any(|m| m.id == l.model));

    let reply = l
        .key
        .chat()
        .create(&chat(&l.model, &json!({})))
        .await
        .unwrap();
    assert_ne!(reply.choices.len(), 0);

    let mut stream = l
        .key
        .chat()
        .create_stream(&chat(
            &l.model,
            &json!({"stream_options": {"include_usage": true}}),
        ))
        .await
        .unwrap();
    let (mut text, mut usage) = (String::new(), false);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.unwrap();
        if let Some(choice) = chunk.choices.first() {
            text.push_str(choice.delta.content.as_deref().unwrap_or_default());
        }
        usage |= chunk.usage.is_some();
    }
    assert_ne!(text, "");
    assert!(usage);

    let prompt: CompletionRequest =
        serde_json::from_value(json!({"model": l.model, "prompt": "One, two,", "max_tokens": 8}))
            .unwrap();
    let reply = l.key.completions().create(&prompt).await.unwrap();
    assert_ne!(reply.choices.len(), 0);
    let mut stream = l.key.completions().create_stream(&prompt).await.unwrap();
    let mut parts = 0;
    while let Some(c) = stream.next().await {
        c.unwrap();
        parts += 1;
    }
    assert!(parts > 0);

    if !l.embed.is_empty() {
        let req: EmbeddingRequest =
            serde_json::from_value(json!({"model": l.embed, "input": ["hello", "world"]})).unwrap();
        assert_eq!(l.key.embeddings().create(&req).await.unwrap().data.len(), 2);
    }
}

#[tokio::test]
async fn typed_errors() {
    let Some(l) = live() else { return };
    let err = l
        .key
        .chat()
        .create(&chat("no-such-model", &json!({})))
        .await
        .unwrap_err();
    let api = err.api().unwrap();
    assert_eq!(api.kind(), ErrorKind::NotFound);
    assert_eq!(api.code.as_deref(), Some("model_not_found"));
    assert!(
        api.request_id
            .as_deref()
            .unwrap_or_default()
            .starts_with("req_")
    );

    let bad = Client::builder()
        .base_url(&l.base)
        .api_key(format!("mk_live_{}", "x".repeat(40)))
        .max_retries(0)
        .build()
        .unwrap();
    let err = bad.models().list().await.unwrap_err();
    assert_eq!(err.api().unwrap().kind(), ErrorKind::Authentication);

    let user = l.session(&l.user_email, &l.user_password).await;
    let err = user
        .call(
            "get_auth_saml__provider__metadata",
            &[("provider", "x")],
            &[],
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.api().unwrap().kind(), ErrorKind::FeatureDisabled);
    let err = user.admin().users().list(&[]).await.unwrap_err();
    assert_eq!(err.api().unwrap().code.as_deref(), Some("admin_required"));
}

#[tokio::test]
async fn own_resources() {
    let Some(l) = live() else { return };
    let me = l.key.me().retrieve().await.unwrap();
    assert_eq!(me.email, l.user_email);
    assert_eq!(l.key.flags().list().await.unwrap().object, "flags");

    let user = l.session(&l.user_email, &l.user_password).await;
    let req = serde_json::from_value(json!({"name": "rust-live"})).unwrap();
    let created = user.api_keys().create(&req).await.unwrap();
    assert!(created.key.starts_with("mk_live_"));
    let page = user
        .api_keys()
        .list(&[("limit", "50".into())])
        .await
        .unwrap();
    assert!(page.data.iter().any(|k| k.id == created.api_key.id));
    user.api_keys()
        .revoke(&created.api_key.id.to_string())
        .await
        .unwrap();
    user.refresh().await.unwrap();
    user.me().retrieve().await.unwrap();
    user.auth().logout().await.unwrap();
}

#[tokio::test]
async fn admin_api() {
    let Some(l) = live() else { return };
    let admin = l.session(&l.admin_email, &l.admin_password).await;
    let users: Vec<Value> = admin
        .list_all("/admin/users", &[("limit", "1".into())])
        .await
        .unwrap();
    assert!(users.iter().any(|u| u["email"] == l.user_email.as_str()));
    admin.admin().stats().await.unwrap();
    admin
        .admin()
        .usage(&[("group_by", "model".into())])
        .await
        .unwrap();
    admin.admin().usage_events(&[]).await.unwrap();
    admin.admin().audit(&[]).await.unwrap();
    assert!(
        admin
            .admin()
            .models()
            .list()
            .await
            .unwrap()
            .data
            .iter()
            .any(|m| m.name == l.model)
    );
    assert_ne!(admin.admin().plans().list().await.unwrap().data.len(), 0);

    let flag = "models.catalog.enabled";
    let err = admin.admin().catalog_get("curated", &[]).await.unwrap_err();
    assert_eq!(err.api().unwrap().kind(), ErrorKind::FeatureDisabled);
    let on: SetOverrideRequest =
        serde_json::from_value(json!({"value": true, "note": "client live test"})).unwrap();
    admin.admin().flags().set_override(flag, &on).await.unwrap();
    let curated = admin.admin().catalog_get("curated", &[]).await;
    admin.admin().flags().clear_override(flag).await.unwrap();
    assert_eq!(curated.unwrap()["object"], "list");
}
