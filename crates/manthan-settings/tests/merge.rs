//! Precedence and merging of settings layers.

use manthan_agent_protocol::{HookEventName, PermissionMode};
use manthan_settings::testing::{file, layers};
use manthan_settings::{HookHandler, SettingsSource as S, read_settings_file};
use pretty_assertions::assert_eq;

#[test]
fn scalars_come_from_the_highest_layer_and_lists_merge() {
    let merged = layers(&[
        (
            S::User,
            r#"{"model": "a/user", "permissions": {"allow": ["Bash(ls:*)"], "defaultMode": "plan"}}"#,
        ),
        (
            S::Project,
            r#"{"model": "a/project", "permissions": {"allow": ["Bash(ls:*)", "Edit(src/**)"], "deny": ["Read(./.env)"]}}"#,
        ),
        (S::CliFlag, r#"{"permissions": {"deny": ["Bash(git push:*)"]}}"#),
    ])
    .merge();
    let model = merged.model.unwrap();
    assert_eq!(
        (model.value.as_str(), model.source),
        ("a/project", S::Project)
    );
    assert_eq!(merged.default_mode.unwrap().value, PermissionMode::Plan);
    let allow: Vec<_> = merged
        .allow
        .iter()
        .map(|r| (r.value.as_str(), r.source))
        .collect();
    assert_eq!(
        allow,
        [("Bash(ls:*)", S::Project), ("Edit(src/**)", S::Project)]
    );
    let deny: Vec<_> = merged.deny.iter().map(|r| r.source).collect();
    assert_eq!(deny, [S::CliFlag, S::Project]);
}

#[test]
fn managed_locks_drop_what_lower_layers_add() {
    let merged = layers(&[
        (
            S::Managed,
            r#"{"allowManagedHooksOnly": true, "allowManagedPermissionRulesOnly": true,
                "permissions": {"deny": ["WebFetch"]},
                "hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "audit"}]}]}}"#,
        ),
        (
            S::User,
            r#"{"permissions": {"allow": ["Bash"]},
                "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "mine"}]}]}}"#,
        ),
    ])
    .merge();
    assert_eq!(merged.allow, []);
    assert_eq!(merged.deny.len(), 1);
    let hooks = &merged.hooks[&HookEventName::PreToolUse];
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].source, S::Managed);
}

#[test]
fn disable_all_hooks_turns_off_its_layer_and_lower_ones() {
    let merged = layers(&[
        (S::Local, r#"{"disableAllHooks": true}"#),
        (
            S::Project,
            r#"{"hooks": {"Stop": [{"hooks": [{"type": "http", "url": "https://hooks.example.org/stop", "timeout": 5}]}]}}"#,
        ),
    ])
    .merge();
    assert_eq!(merged.hooks_disabled_by, Some(S::Local));
    assert_eq!(merged.hooks.len(), 0);
}

#[test]
fn hook_handlers_parse_and_unknown_keys_fail() {
    let f = file(
        r#"{"hooks": {"PostToolUse": [{"matcher": "Edit|Write", "hooks": [
            {"type": "command", "command": "cargo fmt", "timeout": 30},
            {"type": "http", "url": "https://hooks.example.org/x", "headers": {"Authorization": "Bearer ${HOOK_TOKEN}"}}
        ]}]}}"#,
    );
    let m = &f.hooks[&HookEventName::PostToolUse][0];
    assert!(matches!(
        &m.hooks[0],
        HookHandler::Command {
            timeout: Some(30),
            ..
        }
    ));
    assert!(matches!(&m.hooks[1], HookHandler::Http { .. }));
    assert!(serde_json::from_str::<manthan_settings::SettingsFile>(r#"{"hookz": {}}"#).is_err());
    assert!(
        serde_json::from_str::<manthan_settings::SettingsFile>(r#"{"hooks": {"OnTool": []}}"#)
            .is_err()
    );
}

#[test]
fn missing_and_empty_files_read_as_nothing_and_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    assert!(read_settings_file(&path).unwrap().is_none());
    std::fs::write(&path, "  \n").unwrap();
    assert_eq!(
        read_settings_file(&path).unwrap(),
        Some(manthan_settings::SettingsFile::default())
    );
    std::fs::write(&path, "{\"model\": 3}").unwrap();
    let err = read_settings_file(&path).unwrap_err().to_string();
    assert!(err.contains("settings.json"), "{err}");
}

#[test]
fn every_source_has_a_stable_name_and_order() {
    let names: Vec<String> = S::ALL
        .iter()
        .map(|s| {
            serde_json::to_value(s)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        names,
        [
            "managed", "org", "cli_flag", "local", "project", "user", "plugin"
        ]
    );
    assert!(S::Local.is_project() && S::Project.is_project() && !S::User.is_project());
}
