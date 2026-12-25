---
title: Rust
description: Use the Manthan client crate from Rust.
sidebar:
  order: 4
---

By the end of this page you will call your Manthan models, and your server's own API, from an
async Rust program with the `manthan-client` crate. It uses Tokio and `reqwest`, and the request
and response types of the server itself.

## Add it from source

The crate is not on crates.io yet. Point a path dependency at a copy of the Manthan source:

```toml title="Cargo.toml"
[dependencies]
manthan-client = { path = "path/to/manthan/sdk/clients/rust" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
futures = "0.3"
serde_json = "1"
```

`Client::from_env()` reads `MANTHANSDK_BASE_URL` and `MANTHANSDK_API_KEY`; the builder takes
them as arguments.

## Chat and streaming

```rust
use futures::StreamExt as _;
use manthan_client::Client;
use manthan_client::types::openai::chat::ChatCompletionRequest;

#[tokio::main]
async fn main() -> manthan_client::Result<()> {
    let client = Client::builder()
        .base_url("https://your-server.example")
        .api_key(std::env::var("MANTHANSDK_API_KEY").unwrap_or_default())
        .build()?;
    let request: ChatCompletionRequest = serde_json::from_value(serde_json::json!({
        "model": "main-chat",
        "messages": [{"role": "user", "content": "Write a haiku about rivers."}],
    }))
    .expect("valid request");

    let reply = client.chat().create(&request).await?;
    println!("{:?}", reply.choices[0].message.content);

    let mut stream = client.chat().create_stream(&request).await?;
    while let Some(chunk) = stream.next().await {
        if let Some(choice) = chunk?.choices.first() {
            print!("{}", choice.delta.content.as_deref().unwrap_or_default());
        }
    }
    Ok(())
}
```

Dropping the stream closes the connection, and the server stops generating.

## Everything else

- `client.completions()`, `client.embeddings()`, `client.models()`, `client.me()`,
  `client.flags()`.
- `client.auth().login(email, password)` signs in; then `client.api_keys()`, `client.invites()`
  and, for an admin, `client.admin()` (`users()`, `invites()`, `models()`, `plans()`, `flags()`,
  `usage(..)`, `usage_events(..)`, `audit(..)`, `stats()`, aliases, waitlist, catalog).
- `client.list_all(path, query)` follows pages; `client.call(operation_id, params, query, body)`
  reaches any route, with `manthan_client::OPERATIONS` saying which are available.

## Errors

```rust
match client.models().retrieve("nope").await {
    Err(e) => match e.api() {
        Some(api) => println!("{:?} {:?} {:?}", api.kind(), api.code, api.request_id),
        None => println!("not reached: {e}"),
    },
    Ok(model) => println!("{}", model.id),
}
```

`ApiError::kind()` follows the status (`NotFound`, `RateLimit`, `FeatureDisabled`,
`NotAvailableYet`, …), `code` is the server's error code and `error_code()` the typed one.
`Error::Timeout` and `Error::Connection` mean the server was not reached in time.

Builder options: `timeout` (default 600 s; for streams per wait for more bytes), `max_retries`
(default 2), `header(name, value)` for headers on every request.
