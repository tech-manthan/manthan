//! The catalogue in code and the tables of `docs/specs/flags.md` say the same, column by column.

use std::collections::BTreeSet;

use manthan_config::duration::parse_duration;
use manthan_flags::{FlagDef, catalogue};
use manthan_protocol::manthan::flags::{FlagScope, FlagType};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

const SPEC: &str = include_str!("../../../docs/specs/flags.md");

fn all() -> impl Iterator<Item = &'static FlagDef> {
    catalogue::FIXED.iter().chain(catalogue::MODEL_TEMPLATES)
}

/// Cells of every catalogue row: the first cell is a dotted key and there are seven columns.
fn spec_rows() -> Vec<Vec<String>> {
    SPEC.lines()
        .filter(|l| l.starts_with("| `"))
        .map(|line| {
            let line = line.replace("\\|", "\u{1}");
            let line = line.trim().trim_start_matches('|').trim_end_matches('|');
            let cells = line.split(" | ");
            cells
                .map(|c| c.trim().replace('\u{1}', "|"))
                .collect::<Vec<_>>()
        })
        .filter(|cells| cells.len() == 7 && cells[0].contains('.'))
        .collect()
}

fn unquote(text: &str) -> String {
    text.replace('`', "")
}

/// `1 KiB`, `1000000`, `15m`, `0s` → the unit of `FlagDef::min`/`max`.
fn bound(text: &str) -> u64 {
    let text = unquote(text);
    if let Ok(d) = parse_duration(&text) {
        return u64::try_from(d.as_millis()).unwrap();
    }
    let (number, unit) = text.split_once(' ').unwrap_or((&text, ""));
    let unit = match unit {
        "" => 1,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        other => panic!("unknown unit {other}"),
    };
    number.parse::<u64>().unwrap() * unit
}

/// Type, allowed values, minimum and maximum from the `Type` cell.
fn parse_type(cell: &str) -> (FlagType, Vec<String>, Option<u64>, Option<u64>) {
    let (name, rest) = cell.split_once(' ').unwrap_or((cell, ""));
    let flag_type = serde_json::from_value(json!(name)).unwrap();
    if flag_type == FlagType::Enum {
        let allowed = rest.split('|').map(|v| unquote(v.trim())).collect();
        return (flag_type, allowed, None, None);
    }
    let range = rest.trim_start_matches('(').trim_end_matches(')');
    let range = range.split_once('–').map(|(lo, hi)| (bound(lo), bound(hi)));
    (flag_type, vec![], range.map(|r| r.0), range.map(|r| r.1))
}

fn parse_default(flag_type: FlagType, cell: &str) -> Option<Value> {
    if cell.starts_with("model definition") {
        return None;
    }
    let text = unquote(cell.split(" (").next().unwrap());
    Some(match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) if flag_type != FlagType::List => json!(text),
        Err(e) => panic!("{cell}: {e}"),
    })
}

/// Descriptions without Markdown.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("](") {
        let (head, label) = before.rsplit_once('[').unwrap();
        out += head;
        out += label;
        rest = after.split_once(')').unwrap().1;
    }
    (out + rest).replace(['`', '*'], "")
}

#[test]
fn catalogue_matches_the_spec() {
    let rows = spec_rows();
    let keys = |it: &mut dyn Iterator<Item = String>| it.collect::<Vec<_>>();
    let fixed = keys(&mut catalogue::FIXED.iter().map(|d| d.key.to_owned()));
    let templates = keys(&mut catalogue::MODEL_TEMPLATES.iter().map(|d| d.key.to_owned()));
    let (spec_templates, spec_fixed): (Vec<_>, Vec<_>) = rows
        .iter()
        .map(|r| unquote(&r[0]))
        .partition(|k| k.contains("<name>"));
    assert_eq!(fixed, spec_fixed);
    assert_eq!(templates, spec_templates);
    assert_eq!((fixed.len(), templates.len()), (217, 5));

    for row in &rows {
        let key = unquote(&row[0]);
        let def = all().find(|d| d.key == key).unwrap();
        let (flag_type, allowed, min, max) = parse_type(&row[1]);
        assert_eq!(def.flag_type, flag_type, "type of {key}");
        assert_eq!(def.allowed, allowed, "allowed values of {key}");
        assert_eq!((def.min, def.max), (min, max), "range of {key}");
        if let Some(default) = parse_default(flag_type, &row[2]) {
            let ours: Value = serde_json::from_str(def.default_json).unwrap();
            assert_eq!(ours, default, "default of {key}");
        }
        let scopes: Vec<FlagScope> = row[3]
            .split(", ")
            .map(|s| serde_json::from_value(json!(s)).unwrap())
            .collect();
        assert_eq!(def.scopes, scopes, "scopes of {key}");
        assert_eq!(def.client_visible, row[4] == "yes", "CV of {key}");
        assert_eq!(def.restart_required, row[5] == "yes", "RR of {key}");
        assert_eq!(plain(def.description), plain(&row[6]), "{key}");
    }
}

#[test]
fn keys_are_unique() {
    let keys: BTreeSet<_> = all().map(|d| d.key).collect();
    assert_eq!(keys.len(), all().count());
}

/// Threat: T-ADM-04
#[test]
fn no_sensitive_flag_is_client_visible() {
    for def in all().filter(|d| d.client_visible) {
        let key = def.key;
        let sensitive = key.starts_with("auth.signup.email_domains_")
            || key.starts_with("privacy.")
            || key.starts_with("auth.login.")
            || ["limits.max_concurrent_per_key", "ops.log_level"].contains(&key);
        assert!(!sensitive, "{key}");
    }
}

/// Threat: T-SSRF-02
#[test]
fn no_flag_holds_an_outbound_url() {
    for def in all() {
        let text = def.default_json.to_lowercase();
        assert!(!text.contains("://"), "{}", def.key);
        let leaf = def.key.rsplit('.').next().unwrap();
        for word in ["url", "uri", "endpoint", "host", "webhook"] {
            assert!(!leaf.split('_').any(|part| part == word), "{}", def.key);
        }
        let description = def.description.to_lowercase();
        // Not `url`: descriptions talk about the `data:` URLs that clients send.
        for word in ["endpoint", "webhook", "callback", "upstream"] {
            let says = description
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|w| w == word);
            assert!(!says, "{} mentions {word}", def.key);
        }
    }
    // A flag whose name says nothing can still take a URL if it takes free text. Each of these was
    // checked to hold names, domains or a message, never an address to connect to. A new one fails
    // here until it is reviewed the same way and added (T-SSRF-04).
    let reviewed_free_text = [
        "auth.signup.email_domains_allow",
        "auth.signup.email_domains_deny",
        "plans.open_signup",
        "plans.invited",
        "api.extra_params_allowlist",
        "ops.maintenance.message",
        "ops.log_level",
        // Shown as plain text on the front page (React escapes it, nothing turns it into a link);
        // the server never connects anywhere with it.
        "ui.brand.description",
        // Plain text on the status page, checked as one short line like the description.
        "ops.status_page.message",
        "models.<name>.allowed_plans",
        // The agent's policy: names, patterns and text the coding agent reads. The server
        // stores and serves them and never connects anywhere with them; hosts and marketplace
        // addresses are compared by the agent, and hook commands run on the person's machine.
        "agent.sandbox.network_allowlist",
        "agent.mcp.allowed_servers",
        "agent.mcp.denied_servers",
        "agent.plugins.allowed_marketplaces",
        "agent.media.vision_model",
        "agent.memory.org_memory",
        "agent.policy",
    ];
    for def in all() {
        let free = matches!(
            def.flag_type,
            FlagType::String | FlagType::List | FlagType::Json
        );
        // The theme: colours, labels and logos the web UI shows. Each value is checked when it
        // is set (hex colours, one-line text, same-origin paths or data: images), and the server
        // never connects anywhere with it.
        let theme = def.key.starts_with("ui.theme.");
        assert!(
            !free || theme || reviewed_free_text.contains(&def.key),
            "{} takes free text: review it for URLs (T-SSRF-04)",
            def.key
        );
    }
}
