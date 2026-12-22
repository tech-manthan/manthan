//! T-SESS-05 on its own: it captures logs through a thread-local subscriber, which other tests
//! running in the same process would disturb (tracing caches callsite interest per process).

#[path = "server/common.rs"]
mod common;

use std::os::unix::fs::PermissionsExt as _;

use common::*;

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// T-SESS-05: an empty `data.dir` → the key is generated 0600 in a 0700 directory, logged once
/// at info, and its bytes never reach the log.
#[tokio::test]
async fn jwt_key_file_generated_with_mode_0600() {
    let (logs, _guard) = capture();
    let (tmp, loaded) = config("");
    let running = start(loaded).await;
    let data = tmp.path().join("data");
    let key = data.join("jwt-ed25519.pem");
    assert_eq!(mode(&key), 0o600);
    assert_eq!(mode(&data), 0o700);
    running.shutdown().await;

    let text = logs.text();
    let generated: Vec<_> = text
        .lines()
        .filter(|l| l.contains("generated a new access-token signing key"))
        .collect();
    assert_eq!(generated.len(), 1, "{text}");
    assert!(generated[0].contains("\"INFO\""), "{}", generated[0]);
    let pem = std::fs::read_to_string(&key).unwrap();
    for line in pem.lines().filter(|l| !l.starts_with("-----")) {
        assert!(!text.contains(line), "key bytes in the log");
    }

    // A second start reuses the key and says nothing about generating one.
    let (logs, _guard) = capture();
    let running = start(reload(&tmp.path().join("manthan.toml"))).await;
    running.shutdown().await;
    assert!(!logs.text().contains("generated a new"));
}
