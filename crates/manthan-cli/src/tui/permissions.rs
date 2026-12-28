//! `/permissions`: every active rule, numbered, with where it comes from, the settings that
//! were not applied and why, and the audit log's place; `/permissions remove <number or rule>`
//! removes one of the user's own rules (`~/.manthan/settings.json`,
//! `.manthan/settings.local.json`, the command line, this session). Managed, server, built-in
//! and shared project rules stay.

use std::path::Path;

use manthan_permissions::{PermissionEngine, RuleEffect};
use manthan_settings::EffectiveSettings;

/// The panel's lines.
pub fn lines(
    engine: &dyn PermissionEngine,
    settings: &EffectiveSettings,
    audit: Option<&Path>,
) -> Vec<String> {
    let rules = engine.rules();
    let mut lines = vec![format!("mode: {}", engine.mode())];
    if engine.rules_locked() {
        lines.push("managed settings lock the rules: only managed and server rules apply".into());
    }
    if rules.is_empty() {
        lines.push("no rules".into());
    }
    for (i, r) in rules.iter().enumerate() {
        let mark = if r.source.removable() {
            ""
        } else {
            "  (fixed)"
        };
        lines.push(format!(
            "{:>3}. {:<5}  {:<40}  {}{mark}",
            i + 1,
            effect_name(r.effect),
            r.pattern,
            r.source.label()
        ));
    }
    if !settings.ignored.is_empty() {
        lines.push(String::new());
        lines.push("not applied:".into());
        for i in &settings.ignored {
            lines.push(format!(
                "  {} in {}: {}",
                i.key,
                i.source.label(),
                i.reason.describe()
            ));
        }
    }
    if let Some(path) = audit {
        lines.push(String::new());
        lines.push(format!("audit log: {}", path.display()));
    }
    lines.push(String::new());
    lines.push("/permissions remove <number or rule> removes one of your own rules".into());
    lines
}

/// `/permissions <arg>`: `remove <number or rule>`. `Ok` holds the notice, `Err` the error.
pub fn remove(engine: &dyn PermissionEngine, arg: &str) -> Result<String, String> {
    let usage = || "use /permissions or /permissions remove <number or rule>".to_owned();
    let which = arg
        .trim()
        .strip_prefix("remove")
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .ok_or_else(usage)?;
    let rules = engine.rules();
    let found = match which.parse::<usize>() {
        Ok(n) => n.checked_sub(1).and_then(|i| rules.get(i)),
        // By pattern: the user's own rule first, so a fixed one with the same text does not
        // hide it.
        Err(_) => rules
            .iter()
            .filter(|r| r.pattern == which)
            .max_by_key(|r| r.source.removable()),
    };
    let rule = found.ok_or_else(|| format!("no rule {which}; /permissions lists them"))?;
    if !rule.source.removable() {
        return Err(format!(
            "{} comes from {} and cannot be removed here",
            rule.pattern,
            rule.source.label()
        ));
    }
    engine.remove_rule(rule).map_err(|e| e.to_string())?;
    Ok(format!(
        "removed {} {} from {}",
        effect_name(rule.effect),
        rule.pattern,
        rule.source.label()
    ))
}

fn effect_name(effect: RuleEffect) -> &'static str {
    match effect {
        RuleEffect::Allow => "allow",
        RuleEffect::Ask => "ask",
        RuleEffect::Deny => "deny",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use manthan_permissions::testing::StaticPermissionEngine;
    use manthan_permissions::{EnginePolicy, LoadOptions, PermissionDecision, RuleEngine};
    use manthan_settings::{Layers, MergeOptions, SettingsSource, parse_settings};

    fn engine(root: &Path, layers: &[(SettingsSource, &str)]) -> (RuleEngine, EffectiveSettings) {
        let mut l = Layers::new();
        for (source, json) in layers {
            l.push(*source, parse_settings(json, Path::new("test")).unwrap());
        }
        let merged = l.merge_with(MergeOptions {
            project_trusted: false,
        });
        let opts = LoadOptions {
            manthan_home: root.join("home"),
            project_root: root.join("proj"),
            user_home: Some(root.join("user")),
            allow_bypass: false,
            inspect_fs: false,
            trust_project_settings: false,
        };
        let e = RuleEngine::from_settings(opts, &merged, EnginePolicy::default()).unwrap();
        (e, merged)
    }

    #[test]
    fn the_panel_names_sources_and_what_was_not_applied() {
        let tmp = tempfile::tempdir().unwrap();
        let (e, merged) = engine(
            tmp.path(),
            &[
                (
                    SettingsSource::Managed,
                    r#"{"permissions": {"deny": ["Bash(curl:*)"]}}"#,
                ),
                (
                    SettingsSource::CliFlag,
                    r#"{"permissions": {"allow": ["Bash(ls:*)"]}}"#,
                ),
                (
                    SettingsSource::Project,
                    r#"{"permissions": {"allow": ["Bash"]}}"#,
                ),
            ],
        );
        let text = lines(&e, &merged, Some(Path::new("/h/audit.jsonl"))).join("\n");
        assert!(text.starts_with("mode: default"), "{text}");
        assert!(text.contains("  1. deny   Bash(curl:*)"), "{text}");
        assert!(text.contains("managed settings  (fixed)"), "{text}");
        assert!(
            text.contains("Bash(ls:*)") && text.contains("a command-line flag"),
            "{text}"
        );
        assert!(
            text.contains(
                "permissions.allow in .manthan/settings.json: this folder is not trusted"
            ),
            "{text}"
        );
        assert!(text.contains("audit log: /h/audit.jsonl"), "{text}");
    }

    #[test]
    fn remove_takes_a_number_or_a_rule_and_only_the_users_own() {
        let tmp = tempfile::tempdir().unwrap();
        let (e, _) = engine(
            tmp.path(),
            &[
                (
                    SettingsSource::Managed,
                    r#"{"permissions": {"deny": ["Bash(curl:*)"]}}"#,
                ),
                (
                    SettingsSource::CliFlag,
                    r#"{"permissions": {"allow": ["Bash(ls:*)", "Read"]}}"#,
                ),
            ],
        );
        assert!(
            remove(&e, "nonsense")
                .unwrap_err()
                .starts_with("use /permissions")
        );
        assert!(
            remove(&e, "remove")
                .unwrap_err()
                .starts_with("use /permissions")
        );
        assert!(remove(&e, "remove 0").unwrap_err().contains("no rule 0"));
        assert!(
            remove(&e, "remove 9999")
                .unwrap_err()
                .contains("no rule 9999")
        );
        assert!(
            remove(&e, "remove Nope")
                .unwrap_err()
                .contains("no rule Nope")
        );
        let err = remove(&e, "remove 1").unwrap_err();
        assert!(
            err.contains("managed settings") && err.contains("cannot be removed"),
            "{err}"
        );
        assert_eq!(
            remove(&e, "remove Bash(ls:*)").unwrap(),
            "removed allow Bash(ls:*) from a command-line flag"
        );
        assert!(!e.rules().iter().any(|r| r.pattern == "Bash(ls:*)"));
        let n = e.rules().iter().position(|r| r.pattern == "Read").unwrap() + 1;
        assert!(remove(&e, &format!("remove {n}")).unwrap().contains("Read"));
        let none = StaticPermissionEngine::new(PermissionDecision::Allow { rule: None });
        assert!(lines(&none, &EffectiveSettings::default(), None).contains(&"no rules".to_owned()));
    }
}
