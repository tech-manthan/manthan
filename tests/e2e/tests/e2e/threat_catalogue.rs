//! Every test named in `docs/specs/threat-model.md` exists somewhere in the workspace
//! (threat-model.md § How Phase 1 uses this file; exit criterion 8).
//!
//! A test is found as a Rust `fn <name>(`, a vitest `it('<name>'` / `test('<name>'`, or a name
//! mentioned in a script under `web/admin/scripts` or `scripts/` (the bundle and tooling checks).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Backticked words with at least two underscores in threat-model.md that are not test names:
/// columns, settings, metric and parameter names.
const NOT_TESTS: &[&str] = &[
    "access_token_expired",
    "actor_user_id",
    "api_key_env",
    "last_used_at",
    "last_used_ip",
    "manthan_cancel_seconds",
    "per_ip_window",
    "t_max_predict_ms",
    "tokens_per_day",
    "verification_uri_complete",
];

/// Named in the threat model, owned by another workstream, not written yet. Each entry names the
/// request row (`docs/phases/requests.md`) that tracks it. Remove an entry when the test lands;
/// the test below fails if a listed name exists, so the list cannot go stale.
const KNOWN_MISSING: &[(&str, &str)] = &[
    (
        "doctor_checks_forwarded_client_ip",
        "request 90 (1.I doctor)",
    ),
    (
        "doctor_rejects_http_public_url_with_tunnel_provider",
        "request 90 (1.I doctor)",
    ),
    (
        "doctor_reports_service_user_and_file_modes",
        "request 90 (1.I doctor)",
    ),
    (
        "doctor_warns_group_or_world_writable_config",
        "request 90 (1.I doctor)",
    ),
    (
        "doctor_warns_model_without_sha256",
        "request 90 (1.I doctor)",
    ),
    (
        "doctor_warns_relative_llama_server_binary",
        "request 90 (1.I doctor)",
    ),
    (
        "doctor_warns_world_readable_secret_files",
        "request 90 (1.I doctor)",
    ),
];

fn backticked(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter(|w| {
            w.matches('_').count() >= 2
                && !w.ends_with('_')
                && w.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .map(str::to_owned)
        .collect()
}

fn files(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if !["target", "node_modules", "dist", ".git", ".venv"].contains(&name.as_ref()) {
                files(&path, exts, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| exts.contains(&e.to_string_lossy().as_ref()))
        {
            out.push(path);
        }
    }
}

fn read_all(dirs: &[&str], exts: &[&str]) -> String {
    let mut paths = Vec::new();
    for dir in dirs {
        files(&Path::new(ROOT).join(dir), exts, &mut paths);
    }
    paths
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The test names in the threat model.
fn named_tests() -> BTreeSet<String> {
    let threat = std::fs::read_to_string(format!("{ROOT}/docs/specs/threat-model.md")).unwrap();
    let errors = std::fs::read_to_string(format!("{ROOT}/docs/specs/errors.md")).unwrap();
    let codes: BTreeSet<String> = backticked(&errors).into_iter().collect();
    backticked(&threat)
        .into_iter()
        .filter(|w| !codes.contains(w) && !NOT_TESTS.contains(&w.as_str()))
        .collect()
}

/// Threat: all. Fails when a test named in the threat model is missing from the workspace.
#[test]
fn every_threat_model_test_exists() {
    let rust = read_all(&["crates", "tests"], &["rs"]);
    let ts = read_all(&["web/admin/src"], &["ts", "js"]);
    let scripts = read_all(
        &["web/admin/scripts", "scripts"],
        &["mjs", "js", "sh", "py"],
    );
    let names = named_tests();
    assert!(names.len() > 150, "parsed only {} names", names.len());

    let exists = |name: &str| {
        rust.contains(&format!("fn {name}("))
            || ts.contains(&format!("it('{name}'"))
            || ts.contains(&format!("test('{name}'"))
            || ts.contains(&format!("it(\"{name}\""))
            || scripts.contains(name)
    };
    let known: BTreeSet<&str> = KNOWN_MISSING.iter().map(|(n, _)| *n).collect();
    let missing: Vec<&String> = names
        .iter()
        .filter(|n| !exists(n) && !known.contains(n.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "threat-model tests that do not exist: {missing:#?}"
    );
    let landed: Vec<&&str> = known.iter().filter(|n| exists(n)).collect();
    assert!(
        landed.is_empty(),
        "now written, remove from KNOWN_MISSING: {landed:?}"
    );
    let unknown: Vec<&&str> = known.iter().filter(|n| !names.contains(**n)).collect();
    assert!(
        unknown.is_empty(),
        "no longer in the threat model: {unknown:?}"
    );
}
