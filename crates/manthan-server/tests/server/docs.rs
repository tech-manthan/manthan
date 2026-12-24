//! The generated reference pages of the docs site are current (`just docs-gen` writes them).

use std::path::PathBuf;

/// Fails when a flag, a config key or an endpoint changed without regenerating the reference.
#[test]
fn docs_reference_is_current() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/site/src/content/docs");
    let mut stale = Vec::new();
    for (name, text) in manthan_server::docs_gen::pages() {
        let current = std::fs::read_to_string(root.join(name)).unwrap_or_default();
        if current.replace("\r\n", "\n") != text {
            stale.push(name);
        }
    }
    assert!(
        stale.is_empty(),
        "stale generated docs: {stale:?}; run `just docs-gen` and commit the result"
    );
}

/// Every flag of the catalogue has a row with an anchor, which the console links to.
#[test]
fn every_flag_has_an_anchor() {
    let pages = manthan_server::docs_gen::pages();
    let flags = &pages
        .iter()
        .find(|(n, _)| *n == "reference/flags.md")
        .unwrap()
        .1;
    for def in manthan_flags::catalogue::FIXED {
        assert!(
            flags.contains(&format!("id=\"{}\"", def.key)),
            "{}",
            def.key
        );
    }
}
