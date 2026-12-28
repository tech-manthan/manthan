//! The file formats: hook payloads and answers, skills, commands, agents, plugins.

use std::path::{Path, PathBuf};

use manthan_agent_protocol::{HookEventName, PermissionMode};
use manthan_extensibility::Source;
use manthan_extensibility::agents::AgentDefinition;
use manthan_extensibility::commands::SlashCommand;
use manthan_extensibility::hooks::{
    HookEventData, HookInput, HookOutcome, HookOutput, HookPermission, HookRunner,
};
use manthan_extensibility::plugins::{MarketplaceIndex, PluginManifest, PluginSource, tree_digest};
use manthan_extensibility::skills::Skill;
use manthan_extensibility::testing::ScriptedHookRunner;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn hook_input_is_flat_with_the_event_name() {
    let input = HookInput {
        session_id: "thr_x".to_owned(),
        transcript_path: PathBuf::from("/home/dev/.manthan/projects/p/sessions/thr_x.jsonl"),
        cwd: PathBuf::from("/work/demo"),
        permission_mode: PermissionMode::AcceptEdits,
        event: HookEventData::PreToolUse {
            tool_name: "bash".to_owned(),
            tool_input: json!({"command": "npm test"}),
            tool_use_id: "call_1".to_owned(),
        },
    };
    let v = serde_json::to_value(&input).unwrap();
    assert_eq!(v["hook_event_name"], "PreToolUse");
    assert_eq!(v["permission_mode"], "accept-edits");
    assert_eq!(v["tool_input"]["command"], "npm test");
    let back: HookInput = serde_json::from_value(v).unwrap();
    assert_eq!(back, input);
    assert_eq!(back.event.match_key(), Some("bash"));
}

#[test]
fn hook_output_reads_the_usual_shape() {
    let out: HookOutput = serde_json::from_value(json!({
        "continue": true,
        "systemMessage": "checked",
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "no pushes",
            "updatedInput": {"command": "git status"}
        }
    }))
    .unwrap();
    let specific = out.hook_specific_output.unwrap();
    assert_eq!(specific.hook_event_name, Some(HookEventName::PreToolUse));
    assert_eq!(specific.permission_decision, Some(HookPermission::Deny));
    // Unknown fields are ignored, not errors: hook scripts written for other agents still work.
    assert!(serde_json::from_value::<HookOutput>(json!({"other": 1})).is_ok());
}

#[tokio::test]
async fn scripted_runner_answers_per_event() {
    let runner = ScriptedHookRunner::default();
    runner.answer(
        HookEventName::Stop,
        HookOutcome {
            blocked: Some("tests not run".to_owned()),
            ..HookOutcome::default()
        },
    );
    assert!(runner.wants(HookEventName::Stop));
    assert!(!runner.wants(HookEventName::PreToolUse));
    let outcome = runner
        .run(HookInput {
            session_id: "s".to_owned(),
            transcript_path: PathBuf::new(),
            cwd: PathBuf::new(),
            permission_mode: PermissionMode::Default,
            event: HookEventData::Stop {
                stop_hook_active: false,
            },
        })
        .await;
    assert_eq!(outcome.blocked.as_deref(), Some("tests not run"));
    assert_eq!(runner.seen().len(), 1);
}

#[test]
fn skills_need_a_matching_name_and_description() {
    let text = "---\nname: pdf-forms\ndescription: Fill PDF forms. Use when asked to fill a form.\nallowed-tools: [\"Bash(python3:*)\"]\n---\n# Steps\n";
    let skill = Skill::parse(
        text,
        PathBuf::from("/p/.manthan/skills/pdf-forms"),
        Source::Plugin {
            id: "docs@acme".to_owned(),
        },
    )
    .unwrap();
    assert_eq!(skill.qualified_name(), "docs:pdf-forms");
    assert_eq!(skill.meta.allowed_tools, ["Bash(python3:*)"]);
    let wrong_dir = Skill::parse(text, PathBuf::from("/p/skills/other"), Source::Project);
    assert!(wrong_dir.is_err());
    let bad_name = "---\nname: PDF\ndescription: x\n---\n";
    assert!(Skill::parse(bad_name, PathBuf::from("/p/PDF"), Source::User).is_err());
}

#[test]
fn commands_expand_arguments_and_take_their_namespace() {
    let text = "---\ndescription: Review a file\nargument-hint: <file>\n---\nReview $1 carefully. All: $ARGUMENTS\n";
    let cmd = SlashCommand::parse(
        text,
        Path::new("frontend/review.md"),
        PathBuf::from("/p/.manthan/commands/frontend/review.md"),
        Source::Project,
    )
    .unwrap();
    assert_eq!(cmd.name, "review");
    assert_eq!(cmd.namespace.as_deref(), Some("frontend"));
    assert_eq!(
        cmd.expand("src/a.rs  --strict"),
        "Review src/a.rs carefully. All: src/a.rs  --strict\n"
    );
    let plain = SlashCommand::parse(
        "Say hi",
        Path::new("hi.md"),
        PathBuf::from("hi.md"),
        Source::User,
    )
    .unwrap();
    assert_eq!(plain.namespace, None);
    assert_eq!(plain.expand(""), "Say hi");
}

#[test]
fn agents_take_tools_as_text_or_list() {
    let a = AgentDefinition::parse(
        "---\nname: explorer\ndescription: Searches the code\ntools: read, grep , glob\nmodel: inherit\n---\nYou search code and report.\n",
        PathBuf::from("explorer.md"),
        Source::Project,
    )
    .unwrap();
    assert_eq!(a.meta.tools.unwrap().names(), ["read", "grep", "glob"]);
    assert_eq!(a.prompt, "You search code and report.");
    let b = AgentDefinition::parse(
        "---\nname: fixer\ndescription: Fixes\ntools: [edit, bash]\n---\nFix.\n",
        PathBuf::from("fixer.md"),
        Source::User,
    )
    .unwrap();
    assert_eq!(b.meta.tools.unwrap().names(), ["edit", "bash"]);
    assert!(
        AgentDefinition::parse(
            "---\nname: x\ndescription: y\n---\n",
            PathBuf::from("x.md"),
            Source::User
        )
        .is_err()
    );
}

#[test]
fn plugin_manifest_and_marketplace_parse() {
    let manifest: PluginManifest = serde_json::from_value(json!({
        "name": "review-kit",
        "version": "1.2.0",
        "description": "Code review helpers",
        "author": {"name": "Example Team"},
        "license": "MIT",
        "hooks": "./hooks/hooks.json",
        "mcpServers": {"tracker": {"type": "http", "url": "https://mcp.example.org/mcp"}}
    }))
    .unwrap();
    assert_eq!(manifest.name, "review-kit");
    let index: MarketplaceIndex = serde_json::from_value(json!({
        "name": "acme",
        "owner": {"name": "Acme"},
        "plugins": [
            {"name": "review-kit", "source": "./plugins/review-kit", "version": "1.2.0"},
            {"name": "remote", "source": {"source": "git", "url": "https://git.example.org/remote.git", "ref": "v2"}}
        ]
    }))
    .unwrap();
    assert!(matches!(index.plugins[0].source, PluginSource::Relative(_)));
    assert!(matches!(index.plugins[1].source, PluginSource::Remote(_)));
    assert!(serde_json::from_value::<PluginManifest>(json!({"name": "x", "bogus": 1})).is_err());
}

#[test]
fn tree_digest_is_sorted_lines() {
    let mut files = std::collections::BTreeMap::new();
    files.insert("b.md".to_owned(), [1u8; 32]);
    files.insert("a/x.md".to_owned(), [0u8; 32]);
    let text = tree_digest(&files);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].ends_with("  a/x.md") && lines[0].starts_with("0000"));
    assert!(lines[1].starts_with("0101"));
}
