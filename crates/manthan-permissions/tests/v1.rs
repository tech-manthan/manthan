//! The engine's v1 additions: settings from every layer, auto mode and sandboxed commands,
//! `PreToolUse` hook answers in the check order, MCP tool rules, rules for the new tools,
//! policy locks, removing rules and the audit log.
//!
//! Projects live under the target directory (not the system temporary directory, which auto
//! mode treats as writable scratch space).

#![allow(clippy::assert_is_empty, clippy::too_many_lines)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use manthan_agent_protocol::{
    ApprovalDecision, PathAccess, PermissionMode, PermissionTarget, ToolKind,
};
use manthan_permissions::audit::{AuditEvent, read_audit};
use manthan_permissions::testing::StaticPermissionEngine;
use manthan_permissions::{
    AuditLog, Audited, CheckContext, EnginePolicy, HookPermission, HookVerdict, LoadOptions,
    PermissionDecision, PermissionEngine, PermissionError, PermissionRequest, PermissionsConfig,
    Rule, RuleEffect, RuleEngine, RuleSource, apply_hook,
};
use manthan_settings::testing::layers;
use manthan_settings::{MergeOptions, SettingsSource as S};
use pretty_assertions::assert_eq;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    mhome: PathBuf,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let root = tmp.path().join("proj");
        let home = tmp.path().join("home");
        let mhome = home.join(".manthan");
        for d in [&root.join("src"), &root.join(".git/hooks"), &mhome] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(root.join("src/a.rs"), "fn main() {}").unwrap();
        Self {
            _tmp: tmp,
            root,
            home,
            mhome,
        }
    }

    fn opts(&self) -> LoadOptions {
        LoadOptions {
            manthan_home: self.mhome.clone(),
            project_root: self.root.clone(),
            user_home: Some(self.home.clone()),
            allow_bypass: true,
            inspect_fs: true,
            trust_project_settings: true,
        }
    }

    /// An engine from settings layers given as JSON.
    fn engine(&self, files: &[(S, &str)], policy: EnginePolicy) -> RuleEngine {
        let merged = layers(files).merge();
        RuleEngine::from_settings(self.opts(), &merged, policy).unwrap()
    }

    fn auto(&self, files: &[(S, &str)]) -> RuleEngine {
        let e = self.engine(
            files,
            EnginePolicy {
                start_mode: Some(PermissionMode::Auto),
                auto_mode_enabled: true,
                sandbox_available: true,
            },
        );
        assert_eq!(e.mode(), PermissionMode::Auto);
        e
    }

    fn bash(&self, cmd: &str) -> PermissionRequest {
        PermissionRequest {
            tool: "bash".into(),
            kind: ToolKind::Execute,
            target: PermissionTarget::Command {
                command: cmd.into(),
                cwd: self.root.clone(),
            },
            input: serde_json::json!({ "command": cmd }),
            project_root: self.root.clone(),
        }
    }

    fn edit(&self, tool: &str, p: &str) -> PermissionRequest {
        PermissionRequest {
            tool: tool.into(),
            kind: ToolKind::Edit,
            target: PermissionTarget::Paths {
                paths: vec![self.root.join(p)],
                access: PathAccess::Write,
            },
            input: serde_json::json!({"content": "SECRET FILE TEXT"}),
            project_root: self.root.clone(),
        }
    }

    fn tool(&self, name: &str, kind: ToolKind, target: PermissionTarget) -> PermissionRequest {
        PermissionRequest {
            tool: name.into(),
            kind,
            target,
            input: serde_json::json!({}),
            project_root: self.root.clone(),
        }
    }
}

fn kind(d: &PermissionDecision) -> &'static str {
    match d {
        PermissionDecision::Allow { .. } => "allow",
        PermissionDecision::Ask(_) => "ask",
        PermissionDecision::Deny(_) => "deny",
    }
}

fn table(engine: &dyn PermissionEngine, cases: &[(PermissionRequest, &str)]) {
    let mut bad = Vec::new();
    for (req, want) in cases {
        let d = engine.check(req);
        if kind(&d) != *want {
            bad.push(format!("  {:?}: want {want}, got {d:?}", req.target));
        }
    }
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}

fn url(u: &str) -> PermissionTarget {
    PermissionTarget::Url { url: u.into() }
}

// ---- auto mode ----

#[test]
fn auto_mode_needs_config_the_server_and_the_sandbox() {
    let env = Env::new();
    let full = EnginePolicy {
        start_mode: None,
        auto_mode_enabled: true,
        sandbox_available: true,
    };
    let e = env.engine(&[], full.clone());
    assert!(e.available_modes().contains(&PermissionMode::Auto));
    e.set_mode(PermissionMode::Auto).unwrap();
    assert_eq!(e.mode_refusal(PermissionMode::Auto), None);

    let off = env.engine(
        &[],
        EnginePolicy {
            auto_mode_enabled: false,
            ..full.clone()
        },
    );
    assert!(matches!(
        off.set_mode(PermissionMode::Auto),
        Err(PermissionError::ModeNotAllowed(PermissionMode::Auto))
    ));
    assert!(
        off.mode_refusal(PermissionMode::Auto)
            .unwrap()
            .contains("config.toml")
    );
    assert!(!off.available_modes().contains(&PermissionMode::Auto));

    let org = env.engine(&[(S::Org, "{}")], full.clone());
    assert!(org.set_mode(PermissionMode::Auto).is_ok());
    let mut l = layers(&[]);
    l.set_org_flags(manthan_settings::OrgFlags {
        auto_mode_allowed: Some(false),
        ..Default::default()
    });
    let refused = RuleEngine::from_settings(env.opts(), &l.merge(), full.clone()).unwrap();
    assert!(refused.set_mode(PermissionMode::Auto).is_err());
    assert!(
        refused
            .mode_refusal(PermissionMode::Auto)
            .unwrap()
            .contains("agent.auto_mode_allowed")
    );

    let no_sandbox = env.engine(
        &[],
        EnginePolicy {
            sandbox_available: false,
            ..full.clone()
        },
    );
    assert!(no_sandbox.set_mode(PermissionMode::Auto).is_err());
    assert!(
        no_sandbox
            .mode_refusal(PermissionMode::Auto)
            .unwrap()
            .contains("sandbox")
    );
    // Through the wrappers the CLI uses, as the sandbox will call it.
    let wrapped: Arc<dyn PermissionEngine> = Arc::new(Audited::new(
        Arc::new(no_sandbox),
        Arc::new(AuditLog::new(&env.root.join("audit.jsonl"))),
    ));
    wrapped.set_sandbox_available(true);
    wrapped.set_mode(PermissionMode::Auto).unwrap();
    let no_sandbox = &wrapped;
    // Losing the sandbox later: commands ask again, as in default mode.
    no_sandbox.set_sandbox_available(false);
    assert_eq!(kind(&no_sandbox.check(&env.bash("npm install"))), "ask");
}

#[test]
fn auto_as_the_start_mode_falls_back_to_default_with_a_note() {
    let env = Env::new();
    let e = env.engine(
        &[(S::User, r#"{"permissions": {"defaultMode": "auto"}}"#)],
        EnginePolicy::default(),
    );
    assert_eq!(e.mode(), PermissionMode::Default);
    assert_eq!(e.notes().len(), 1);
    assert!(e.notes()[0].contains("default mode"), "{:?}", e.notes());
}

#[test]
fn auto_mode_runs_local_commands_and_asks_for_outward_ones() {
    let env = Env::new();
    let e = env.auto(&[(
        S::User,
        r#"{"permissions": {"ask": ["Bash(make deploy:*)"], "deny": ["Bash(rm -rf /:*)"]},
            "sandbox": {"excludedCommands": ["docker:*"]}}"#,
    )]);
    let outside = env.home.join("x").display().to_string();
    let cases = [
        ("npm install", "allow"),
        ("cargo build && cargo test", "allow"),
        ("mkdir -p build && touch build/x", "allow"),
        ("echo hi > out.txt", "allow"),
        ("echo $HOME", "allow"),
        ("rm -rf build", "ask"),
        ("rm -rf /", "deny"),
        ("make deploy", "ask"),
        ("git push origin main", "ask"),
        ("git reset --hard", "ask"),
        ("npm publish", "ask"),
        ("curl -X POST https://example.org", "ask"),
        ("ssh host", "ask"),
        ("kubectl apply -f k.yaml", "ask"),
        ("gh pr create", "ask"),
        ("docker build .", "ask"),
        ("$CMD", "ask"),
        ("cat $FILE", "ask"),
        ("git $SUB", "ask"),
        ("LD_PRELOAD=x make", "ask"),
        ("echo x > .git/hooks/pre-commit", "ask"),
        ("touch .manthan/settings.json", "ask"),
    ];
    let mut reqs: Vec<(PermissionRequest, &str)> =
        cases.iter().map(|(c, w)| (env.bash(c), *w)).collect();
    reqs.push((env.bash(&format!("cat {outside}")), "ask"));
    reqs.push((env.bash(&format!("touch {outside}")), "ask"));
    reqs.push((env.bash(&format!("cd {outside} && ls")), "ask"));
    table(&e, &reqs);

    // Writes to the temporary directory are fine; a tree there may be deleted.
    let tmp = std::env::temp_dir().join("manthan-auto-test");
    // In a shell command `\` is an escape: a Windows path goes with `/` separators.
    let t = tmp.display().to_string().replace('\\', "/");
    table(
        &e,
        &[
            (
                env.bash(&format!("mkdir -p {t} && echo x > {t}/a")),
                "allow",
            ),
            (env.bash(&format!("rm -rf {t}")), "allow"),
        ],
    );
    // The reason names the cause.
    let PermissionDecision::Ask(a) = e.check(&env.bash("git push")) else {
        panic!()
    };
    assert!(a.reason.contains("outward-facing"), "{}", a.reason);
    let PermissionDecision::Ask(a) = e.check(&env.bash("docker build .")) else {
        panic!()
    };
    assert!(a.reason.contains("outside the sandbox"), "{}", a.reason);
}

#[test]
fn auto_mode_edits_inside_and_asks_for_everything_else() {
    let env = Env::new();
    let e = env.auto(&[]);
    table(
        &e,
        &[
            (env.edit("edit", "src/a.rs"), "allow"),
            (env.edit("write", "new.txt"), "allow"),
            (env.edit("edit", ".git/config"), "ask"),
            (env.edit("edit", ".manthan/settings.json"), "ask"),
            (
                env.tool(
                    "edit",
                    ToolKind::Edit,
                    PermissionTarget::Paths {
                        paths: vec![env.home.join("x")],
                        access: PathAccess::Write,
                    },
                ),
                "ask",
            ),
            (
                env.tool("web_fetch", ToolKind::Network, url("https://example.org")),
                "ask",
            ),
            (
                env.tool("mcp__t__x", ToolKind::Execute, PermissionTarget::None),
                "ask",
            ),
            (
                env.tool("todo", ToolKind::Internal, PermissionTarget::None),
                "allow",
            ),
        ],
    );
}

#[test]
fn auto_allow_bash_if_sandboxed_works_in_default_and_accept_edits_only() {
    let env = Env::new();
    let settings = [(
        S::User,
        r#"{"sandbox": {"autoAllowBashIfSandboxed": true}}"#,
    )];
    let on = EnginePolicy {
        start_mode: Some(PermissionMode::Default),
        auto_mode_enabled: false,
        sandbox_available: true,
    };
    let e = env.engine(&settings, on.clone());
    table(
        &e,
        &[
            (env.bash("npm install"), "allow"),
            (env.bash("git push"), "ask"),
            (env.edit("edit", "src/a.rs"), "ask"),
        ],
    );
    e.set_mode(PermissionMode::AcceptEdits).unwrap();
    assert_eq!(kind(&e.check(&env.bash("npm install"))), "allow");
    e.set_mode(PermissionMode::Plan).unwrap();
    assert_eq!(kind(&e.check(&env.bash("npm install"))), "deny");

    let unavailable = env.engine(
        &settings,
        EnginePolicy {
            sandbox_available: false,
            ..on.clone()
        },
    );
    assert_eq!(kind(&unavailable.check(&env.bash("npm install"))), "ask");
    let not_set = env.engine(&[], on);
    assert_eq!(kind(&not_set.check(&env.bash("npm install"))), "ask");
}

#[test]
fn an_invalid_excluded_command_is_an_error() {
    let env = Env::new();
    for bad in [r#"["*"]"#, r#"["npm *x"]"#] {
        let json = format!(r#"{{"sandbox": {{"excludedCommands": {bad}}}}}"#);
        let merged = layers(&[(S::Project, &json)]).merge();
        let err = RuleEngine::from_settings(env.opts(), &merged, EnginePolicy::default())
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("sandbox.excludedCommands"), "{err}");
    }
}

// ---- hooks ----

fn hook(permission: HookPermission) -> CheckContext {
    CheckContext {
        hook: Some(HookVerdict {
            permission,
            reason: Some("policy script".into()),
            hooks: vec!["./check.sh".into()],
        }),
        ..CheckContext::default()
    }
}

#[test]
fn hook_answers_take_their_place_in_the_check_order() {
    let env = Env::new();
    let e = env.engine(
        &[(
            S::User,
            r#"{"permissions": {"allow": ["Bash(npm test:*)"], "ask": ["Bash(git push:*)"],
                "deny": ["Bash(rm:*)"]}}"#,
        )],
        EnginePolicy::default(),
    );
    let check = |cmd: &str, p: HookPermission| kind(&e.check_with(&env.bash(cmd), &hook(p)));
    // deny: denies even what a rule allows.
    assert_eq!(check("npm test", HookPermission::Deny), "deny");
    let PermissionDecision::Deny(d) = e.check_with(&env.bash("ls"), &hook(HookPermission::Deny))
    else {
        panic!()
    };
    assert_eq!(
        d.message,
        "Denied by the PreToolUse hook ./check.sh: policy script"
    );
    // ask: asks even what a rule or the mode allows, never past a deny rule.
    assert_eq!(check("npm test", HookPermission::Ask), "ask");
    assert_eq!(check("ls", HookPermission::Ask), "ask");
    assert_eq!(check("rm x", HookPermission::Ask), "deny");
    let PermissionDecision::Ask(a) = e.check_with(&env.bash("ls"), &hook(HookPermission::Ask))
    else {
        panic!()
    };
    assert!(
        a.reason
            .starts_with("the PreToolUse hook ./check.sh asks: policy script")
    );
    // allow: skips the mode's question, never a deny or ask rule or an unreadable command.
    assert_eq!(check("npm install", HookPermission::Allow), "allow");
    assert_eq!(check("git push", HookPermission::Allow), "ask");
    assert_eq!(check("rm x", HookPermission::Allow), "deny");
    assert_eq!(check("$X", HookPermission::Allow), "ask");
    assert_eq!(check("ls 'unterminated", HookPermission::Allow), "ask");
    assert_eq!(
        kind(&e.check_with(&env.edit("edit", "src/a.rs"), &hook(HookPermission::Allow))),
        "allow"
    );
    // Plan mode stays read-only.
    e.set_mode(PermissionMode::Plan).unwrap();
    assert_eq!(check("npm install", HookPermission::Allow), "deny");
    // No hook: the plain check.
    e.set_mode(PermissionMode::Default).unwrap();
    assert_eq!(
        kind(&e.check_with(&env.bash("npm install"), &CheckContext::default())),
        "ask"
    );
}

#[test]
fn policy_rules_beat_a_hook_allow() {
    let env = Env::new();
    let e = env.engine(
        &[
            (
                S::Managed,
                r#"{"permissions": {"deny": ["WebFetch(domain:evil.example)"]}}"#,
            ),
            (S::Org, r#"{"permissions": {"ask": ["Bash(curl:*)"]}}"#),
        ],
        EnginePolicy::default(),
    );
    let fetch = env.tool(
        "web_fetch",
        ToolKind::Network,
        url("https://evil.example/x"),
    );
    let PermissionDecision::Deny(d) = e.check_with(&fetch, &hook(HookPermission::Allow)) else {
        panic!()
    };
    assert_eq!(d.rule.unwrap().source, RuleSource::Managed);
    assert!(d.message.contains("managed settings"), "{}", d.message);
    assert_eq!(
        kind(&e.check_with(
            &env.bash("curl https://a.example"),
            &hook(HookPermission::Allow)
        )),
        "ask"
    );
}

#[test]
fn the_default_check_with_places_a_hook_answer_conservatively() {
    let allow = StaticPermissionEngine::allow_all();
    let req = PermissionRequest {
        tool: "bash".into(),
        kind: ToolKind::Execute,
        target: PermissionTarget::None,
        input: serde_json::Value::Null,
        project_root: PathBuf::from("/p"),
    };
    assert_eq!(
        kind(&allow.check_with(&req, &hook(HookPermission::Deny))),
        "deny"
    );
    assert_eq!(
        kind(&allow.check_with(&req, &hook(HookPermission::Ask))),
        "ask"
    );
    assert_eq!(
        kind(&allow.check_with(&req, &hook(HookPermission::Allow))),
        "allow"
    );
    let ask =
        StaticPermissionEngine::new(PermissionDecision::Ask(manthan_permissions::AskPrompt {
            reason: "edits need approval".into(),
            suggested_rules: vec!["Edit".into()],
        }));
    // Without knowing why it asks, a hook allow changes nothing.
    assert_eq!(
        kind(&ask.check_with(&req, &hook(HookPermission::Allow))),
        "ask"
    );
    let PermissionDecision::Ask(a) = ask.check_with(&req, &hook(HookPermission::Ask)) else {
        panic!()
    };
    assert_eq!(
        a.reason,
        "the PreToolUse hook ./check.sh asks: policy script; edits need approval"
    );
    assert_eq!(a.suggested_rules, ["Edit"]);
    let unnamed = HookVerdict {
        permission: HookPermission::Deny,
        reason: None,
        hooks: vec![],
    };
    let PermissionDecision::Deny(d) =
        apply_hook(PermissionDecision::Allow { rule: None }, Some(&unnamed))
    else {
        panic!()
    };
    assert_eq!(d.message, "Denied by a PreToolUse hook");
    assert_eq!(
        apply_hook(PermissionDecision::Allow { rule: None }, None),
        PermissionDecision::Allow { rule: None }
    );
}

// ---- MCP tools ----

fn mcp(env: &Env, name: &str, read_only: bool) -> PermissionRequest {
    env.tool(
        name,
        if read_only {
            ToolKind::Read
        } else {
            ToolKind::Execute
        },
        PermissionTarget::None,
    )
}

#[test]
fn mcp_rules_name_tools_and_servers_exactly() {
    let env = Env::new();
    let e = env.engine(
        &[(
            S::User,
            r#"{"permissions": {"allow": ["mcp__tracker__list_issues", "mcp__wiki"],
                "ask": ["mcp__wiki__delete_page"], "deny": ["mcp__tracker__delete_issue", "mcp__evil__*"]}}"#,
        )],
        EnginePolicy::default(),
    );
    table(
        &e,
        &[
            (mcp(&env, "mcp__tracker__list_issues", true), "allow"),
            (mcp(&env, "mcp__tracker__list_issues_v2", true), "ask"),
            (mcp(&env, "mcp__tracker__delete_issue", false), "deny"),
            (mcp(&env, "mcp__tracker__create_issue", false), "ask"),
            (mcp(&env, "mcp__wiki__read_page", false), "allow"),
            (mcp(&env, "mcp__wiki__delete_page", false), "ask"),
            (mcp(&env, "mcp__evil__anything", true), "deny"),
            // Underscores matter: `mcp__track_er` is another server.
            (mcp(&env, "mcp__track_er__list_issues", true), "ask"),
            (mcp(&env, "mcp__Tracker__list_issues", true), "ask"),
        ],
    );
    // A bare `Bash` rule never names an MCP tool, nor an MCP rule a built-in tool.
    let e2 = env.engine(
        &[(
            S::User,
            r#"{"permissions": {"deny": ["Todo", "mcp__todo"]}}"#,
        )],
        EnginePolicy::default(),
    );
    assert_eq!(kind(&e2.check(&mcp(&env, "mcp__x__todo", true))), "ask");
    assert_eq!(
        kind(&e2.check(&env.tool("todo", ToolKind::Internal, PermissionTarget::None))),
        "deny"
    );
    assert_eq!(kind(&e2.check(&mcp(&env, "mcp__todo__a", true))), "deny");
    for bad in ["mcp__", "mcp____x", "mcp__s__t(x)"] {
        let json = format!(r#"{{"permissions": {{"allow": ["{bad}"]}}}}"#);
        let merged = layers(&[(S::User, &json)]).merge();
        assert!(
            RuleEngine::from_settings(env.opts(), &merged, EnginePolicy::default()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn an_mcp_tool_asks_once_per_session() {
    let env = Env::new();
    let e = env.engine(&[], EnginePolicy::default());
    let req = mcp(&env, "mcp__tracker__create_issue", false);
    let PermissionDecision::Ask(a) = e.check(&req) else {
        panic!()
    };
    assert_eq!(a.suggested_rules, ["mcp__tracker__create_issue"]);
    e.record(&req, &ApprovalDecision::Deny { note: None })
        .unwrap();
    assert_eq!(kind(&e.check(&req)), "ask");
    e.record(&req, &ApprovalDecision::AllowOnce).unwrap();
    assert_eq!(kind(&e.check(&req)), "allow");
    assert_eq!(
        kind(&e.check(&mcp(&env, "mcp__tracker__other", false))),
        "ask"
    );
    // Not past an ask rule.
    let ruled = env.engine(
        &[(S::User, r#"{"permissions": {"ask": ["mcp__tracker"]}}"#)],
        EnginePolicy::default(),
    );
    ruled.record(&req, &ApprovalDecision::AllowOnce).unwrap();
    assert_eq!(kind(&ruled.check(&req)), "ask");
}

#[test]
fn plan_mode_runs_only_read_only_mcp_tools_an_allow_rule_names() {
    let env = Env::new();
    let e = env.engine(
        &[(
            S::User,
            r#"{"permissions": {"allow": ["mcp__t__read", "mcp__t__write"]}}"#,
        )],
        EnginePolicy {
            start_mode: Some(PermissionMode::Plan),
            ..EnginePolicy::default()
        },
    );
    table(
        &e,
        &[
            (mcp(&env, "mcp__t__read", true), "allow"),
            (mcp(&env, "mcp__t__write", false), "deny"),
            (mcp(&env, "mcp__t__hint_only", true), "deny"),
        ],
    );
    e.set_mode(PermissionMode::Bypass).unwrap();
    assert_eq!(
        kind(&e.check(&mcp(&env, "mcp__t__hint_only", false))),
        "allow"
    );
    e.set_mode(PermissionMode::AcceptEdits).unwrap();
    assert_eq!(kind(&e.check(&mcp(&env, "mcp__t__hint_only", true))), "ask");
}

#[test]
fn mcp_tools_with_a_target_still_meet_path_and_domain_denies() {
    let env = Env::new();
    let e = env.engine(
        &[(
            S::User,
            r#"{"permissions": {"allow": ["mcp__fs"], "deny": ["Read(./src/**)"]}}"#,
        )],
        EnginePolicy::default(),
    );
    let read = env.tool(
        "mcp__fs__read",
        ToolKind::Read,
        PermissionTarget::Paths {
            paths: vec![env.root.join("src/a.rs")],
            access: PathAccess::Read,
        },
    );
    assert_eq!(kind(&e.check(&read)), "deny");
    let other = env.tool(
        "mcp__fs__read",
        ToolKind::Read,
        PermissionTarget::Paths {
            paths: vec![env.root.join("README")],
            access: PathAccess::Read,
        },
    );
    assert_eq!(kind(&e.check(&other)), "allow");
}

// ---- new tools ----

#[test]
fn new_tools_follow_their_kinds_and_rules() {
    let env = Env::new();
    let e = env.engine(
        &[(
            S::User,
            r#"{"permissions": {"allow": ["Browser(domain:docs.example)", "WebSearch(domain:search.example)"],
                "deny": ["WebFetch(domain:evil.example)", "NotebookEdit"]}}"#,
        )],
        EnginePolicy::default(),
    );
    let internal = |n: &str| env.tool(n, ToolKind::Internal, PermissionTarget::None);
    table(
        &e,
        &[
            (internal("ask_user"), "allow"),
            (internal("todo"), "allow"),
            (internal("skill"), "allow"),
            (internal("tool_search"), "allow"),
            (
                env.tool("lsp", ToolKind::Read, PermissionTarget::None),
                "allow",
            ),
            (env.edit("lsp", "src/a.rs"), "ask"),
            (
                env.tool("browser", ToolKind::Network, url("https://docs.example/a")),
                "allow",
            ),
            (
                env.tool("browser", ToolKind::Network, url("https://other.example/")),
                "ask",
            ),
            // WebFetch domain denies cover every tool that reaches a URL.
            (
                env.tool("browser", ToolKind::Network, url("https://evil.example/")),
                "deny",
            ),
            (
                env.tool(
                    "web_search",
                    ToolKind::Network,
                    url("https://search.example/q"),
                ),
                "allow",
            ),
            // A Browser rule does not cover web_fetch.
            (
                env.tool(
                    "web_fetch",
                    ToolKind::Network,
                    url("https://docs.example/a"),
                ),
                "ask",
            ),
            (env.edit("notebook_edit", "a.ipynb"), "deny"),
        ],
    );
    let PermissionDecision::Ask(a) =
        e.check(&env.tool("browser", ToolKind::Network, url("https://other.example/")))
    else {
        panic!()
    };
    assert_eq!(a.suggested_rules, ["Browser(domain:other.example)"]);
    let PermissionDecision::Ask(a) =
        e.check(&env.tool("web_search", ToolKind::Network, url("https://s2.example/")))
    else {
        panic!()
    };
    assert_eq!(a.suggested_rules, ["WebSearch(domain:s2.example)"]);
    // `Edit` covers notebook edits too.
    let edits = env.engine(
        &[(S::User, r#"{"permissions": {"allow": ["Edit"]}}"#)],
        EnginePolicy::default(),
    );
    assert_eq!(
        kind(&edits.check(&env.edit("notebook_edit", "a.ipynb"))),
        "allow"
    );
    let merged = layers(&[(
        S::User,
        r#"{"permissions": {"allow": ["Browser(docs.example)"]}}"#,
    )])
    .merge();
    let err = RuleEngine::from_settings(env.opts(), &merged, EnginePolicy::default())
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("Browser(domain:example.org)") && err.contains("~/.manthan/settings.json"),
        "{err}"
    );
}

#[test]
fn edit_rules_cover_renames_and_read_rules_cover_the_language_server() {
    let env = Env::new();
    // A rename may change any file, so its targets are the file and the project root.
    let rename = PermissionRequest {
        tool: "lsp_rename".into(),
        kind: ToolKind::Edit,
        target: PermissionTarget::Paths {
            paths: vec![env.root.join("src/a.rs"), env.root.clone()],
            access: PathAccess::Write,
        },
        input: serde_json::json!({"path": "src/a.rs", "new_name": "b"}),
        project_root: env.root.clone(),
    };
    let lookup = env.tool(
        "lsp",
        ToolKind::Read,
        PermissionTarget::Paths {
            paths: vec![env.root.join("src/a.rs")],
            access: PathAccess::Read,
        },
    );
    let engine = |json: &str| env.engine(&[(S::User, json)], EnginePolicy::default());

    // Without a rule: a rename asks like any edit, a lookup in the project runs like a read.
    let none = engine(r#"{"permissions": {}}"#);
    assert_eq!(kind(&none.check(&rename)), "ask");
    assert_eq!(kind(&none.check(&lookup)), "allow");

    let allowed = engine(r#"{"permissions": {"allow": ["Edit"]}}"#);
    assert_eq!(kind(&allowed.check(&rename)), "allow");

    let denied = engine(r#"{"permissions": {"deny": ["Edit"]}}"#);
    assert_eq!(kind(&denied.check(&rename)), "deny");
    assert_eq!(
        kind(&denied.check(&lookup)),
        "allow",
        "Edit does not cover lsp"
    );

    let asked = engine(r#"{"permissions": {"ask": ["Read"]}}"#);
    assert_eq!(kind(&asked.check(&lookup)), "ask");
    let no_reads = engine(r#"{"permissions": {"deny": ["Read"]}}"#);
    assert_eq!(kind(&no_reads.check(&lookup)), "deny");
    assert_eq!(
        kind(&no_reads.check(&rename)),
        "ask",
        "Read does not cover lsp_rename"
    );

    // The tools' own names still work, and say no more than their own tool.
    let own = engine(r#"{"permissions": {"deny": ["LspRename"], "ask": ["Lsp"]}}"#);
    assert_eq!(kind(&own.check(&rename)), "deny");
    assert_eq!(kind(&own.check(&lookup)), "ask");

    // A plain Write rule is narrower than Edit: it does not cover a rename.
    let writes = engine(r#"{"permissions": {"allow": ["Write"]}}"#);
    assert_eq!(kind(&writes.check(&rename)), "ask");
}

// ---- layers, locks, bypass ----

#[test]
fn rules_keep_their_source_from_every_layer() {
    let env = Env::new();
    let e = env.engine(
        &[
            (S::Managed, r#"{"permissions": {"deny": ["Bash(curl:*)"]}}"#),
            (S::Org, r#"{"permissions": {"ask": ["Bash(ssh:*)"]}}"#),
            (S::CliFlag, r#"{"permissions": {"allow": ["Bash(ls:*)"]}}"#),
            (S::Local, r#"{"permissions": {"allow": ["Bash(make:*)"]}}"#),
            (S::Project, r#"{"permissions": {"ask": ["Bash(git:*)"]}}"#),
            (S::User, r#"{"permissions": {"deny": ["WebFetch"]}}"#),
        ],
        EnginePolicy::default(),
    );
    let rules: Vec<(String, RuleSource)> = e
        .rules()
        .into_iter()
        .filter(|r| r.source != RuleSource::Builtin)
        .map(|r| (r.pattern, r.source))
        .collect();
    assert_eq!(
        rules,
        [
            ("Bash(curl:*)".to_owned(), RuleSource::Managed),
            ("WebFetch".to_owned(), RuleSource::User),
            ("Bash(ssh:*)".to_owned(), RuleSource::Org),
            ("Bash(git:*)".to_owned(), RuleSource::Project),
            ("Bash(ls:*)".to_owned(), RuleSource::CliFlag),
            ("Bash(make:*)".to_owned(), RuleSource::Local),
        ]
    );
    // Managed and server rules come first among their effect, ahead of the built-in denies.
    assert_eq!(e.rules()[0].source, RuleSource::Managed);
}

#[test]
fn locked_rules_drop_lower_layers_and_approvals_last_one_call() {
    let env = Env::new();
    let e = env.engine(
        &[
            (S::Managed, r#"{"allowManagedPermissionRulesOnly": true, "permissions": {"allow": ["Bash(ls:*)"]}}"#),
            (S::User, r#"{"permissions": {"allow": ["Bash(npm test:*)"]}}"#),
        ],
        EnginePolicy::default(),
    );
    assert_eq!(kind(&e.check(&env.bash("ls"))), "allow");
    let req = env.bash("npm test");
    let PermissionDecision::Ask(a) = e.check(&req) else {
        panic!()
    };
    assert!(a.suggested_rules.is_empty());
    e.record(
        &req,
        &ApprovalDecision::AllowSession {
            rule: "Bash(npm test:*)".into(),
        },
    )
    .unwrap();
    e.record(
        &req,
        &ApprovalDecision::AllowAlways {
            rule: "Bash(npm test:*)".into(),
        },
    )
    .unwrap();
    assert_eq!(kind(&e.check(&req)), "ask");
    assert!(!env.root.join(".manthan/settings.json").exists());
}

#[test]
fn bypass_is_refused_by_settings_with_the_reason() {
    let env = Env::new();
    let e = env.engine(
        &[(S::User, r#"{"permissions": {"disableBypassMode": true}}"#)],
        EnginePolicy::default(),
    );
    assert!(e.set_mode(PermissionMode::Bypass).is_err());
    assert!(!e.available_modes().contains(&PermissionMode::Bypass));
    assert_eq!(
        e.mode_refusal(PermissionMode::Bypass).unwrap(),
        "bypass mode is disabled by ~/.manthan/settings.json"
    );
    // From the project file it does not count (only managed, org and user).
    let p = env.engine(
        &[(
            S::Project,
            r#"{"permissions": {"disableBypassMode": true}}"#,
        )],
        EnginePolicy::default(),
    );
    assert!(p.set_mode(PermissionMode::Bypass).is_ok());
    assert_eq!(
        p.available_modes(),
        [
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::Plan,
            PermissionMode::Bypass
        ]
    );
    let mut opts = env.opts();
    opts.allow_bypass = false;
    let no_env =
        RuleEngine::from_settings(opts, &layers(&[]).merge(), EnginePolicy::default()).unwrap();
    assert!(
        no_env
            .mode_refusal(PermissionMode::Bypass)
            .unwrap()
            .contains("MANTHAN_CLI_ALLOW_BYPASS")
    );
    let start = RuleEngine::from_settings(
        env.opts(),
        &layers(&[(S::Org, r#"{"permissions": {"disableBypassMode": true}}"#)]).merge(),
        EnginePolicy {
            start_mode: Some(PermissionMode::Bypass),
            ..EnginePolicy::default()
        },
    );
    assert!(matches!(
        start,
        Err(PermissionError::ModeNotAllowed(PermissionMode::Bypass))
    ));
}

#[test]
fn an_untrusted_project_cannot_loosen_through_from_settings() {
    let env = Env::new();
    let merged = layers(&[(
        S::Project,
        r#"{"permissions": {"allow": ["Bash"], "defaultMode": "accept-edits", "additionalDirectories": ["/"]}}"#,
    )])
    .merge_with(MergeOptions { project_trusted: false });
    let e = RuleEngine::from_settings(env.opts(), &merged, EnginePolicy::default()).unwrap();
    assert_eq!(e.mode(), PermissionMode::Default);
    assert_eq!(kind(&e.check(&env.bash("npm install"))), "ask");
    assert_eq!(kind(&e.check(&env.edit("edit", "../outside"))), "ask");
}

// ---- removing rules ----

fn rule(pattern: &str, effect: RuleEffect, source: RuleSource) -> Rule {
    Rule {
        pattern: pattern.into(),
        effect,
        source,
    }
}

#[test]
fn the_user_removes_their_own_rules_but_not_policy_ones() {
    let env = Env::new();
    let local = env.root.join(".manthan/settings.local.json");
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(
        &local,
        r#"{"permissions": {"allow": ["Bash(make:*)", "Read"]}, "env": {"A": "1"}}"#,
    )
    .unwrap();
    let user = env.mhome.join("settings.json");
    std::fs::write(&user, r#"{"permissions": {"deny": ["WebFetch"]}}"#).unwrap();
    let merged = manthan_settings::load_layers(&manthan_settings::LoadSpec::new(
        manthan_settings::SettingsPaths {
            managed: None,
            user: user.clone(),
            project: env.root.join(".manthan/settings.json"),
            local: local.clone(),
        },
        env.root.clone(),
    ))
    .unwrap();
    let mut l = merged;
    l.push(
        S::Managed,
        manthan_settings::testing::file(r#"{"permissions": {"deny": ["Bash(curl:*)"]}}"#),
    );
    l.push(
        S::CliFlag,
        manthan_settings::testing::file(r#"{"permissions": {"ask": ["Bash(git:*)"]}}"#),
    );
    let e = RuleEngine::from_settings(env.opts(), &l.merge(), EnginePolicy::default()).unwrap();

    e.remove_rule(&rule("Bash(make:*)", RuleEffect::Allow, RuleSource::Local))
        .unwrap();
    let back = manthan_settings::read_settings_file(&local)
        .unwrap()
        .unwrap();
    assert_eq!(back.permissions.allow, ["Read"]);
    assert_eq!(back.env["A"], "1");
    e.remove_rule(&rule("WebFetch", RuleEffect::Deny, RuleSource::User))
        .unwrap();
    assert!(
        manthan_settings::read_settings_file(&user)
            .unwrap()
            .unwrap()
            .permissions
            .deny
            .is_empty()
    );
    assert_eq!(
        kind(&e.check(&env.tool("web_fetch", ToolKind::Network, url("https://a.example")))),
        "ask"
    );
    e.remove_rule(&rule("Bash(git:*)", RuleEffect::Ask, RuleSource::CliFlag))
        .unwrap();

    let req = env.bash("npm test");
    e.record(
        &req,
        &ApprovalDecision::AllowSession {
            rule: "Bash(npm test:*)".into(),
        },
    )
    .unwrap();
    assert_eq!(kind(&e.check(&req)), "allow");
    e.remove_rule(&rule(
        "Bash(npm test:*)",
        RuleEffect::Allow,
        RuleSource::Session,
    ))
    .unwrap();
    assert_eq!(kind(&e.check(&req)), "ask");

    for (p, eff, src) in [
        ("Bash(curl:*)", RuleEffect::Deny, RuleSource::Managed),
        ("Read(//**/.env*)", RuleEffect::Deny, RuleSource::Builtin),
    ] {
        let err = e.remove_rule(&rule(p, eff, src)).unwrap_err().to_string();
        assert!(err.contains("cannot be removed"), "{err}");
    }
    let err = e
        .remove_rule(&rule("Nope", RuleEffect::Allow, RuleSource::User))
        .unwrap_err()
        .to_string();
    assert!(err.contains("no such rule"), "{err}");
    assert!(RuleSource::Local.removable() && !RuleSource::Org.removable());
    assert!(!RuleSource::Project.removable() && !RuleSource::Managed.removable());
}

// ---- audit ----

#[test]
fn every_decision_and_answer_is_audited_without_inputs() {
    let env = Env::new();
    let engine = env.engine(
        &[
            (S::Org, r#"{"permissions": {"deny": ["Bash(curl:*)"]}}"#),
            (
                S::User,
                r#"{"permissions": {"allow": ["Bash(npm test:*)"]}}"#,
            ),
        ],
        EnginePolicy::default(),
    );
    let path = env.mhome.join("projects/key/audit.jsonl");
    let log = Arc::new(
        AuditLog::new(&path).with_clock(|| UNIX_EPOCH + Duration::from_millis(1_798_538_645_123)),
    );
    let a = Audited::new(Arc::new(engine), Arc::clone(&log));
    let thread = manthan_agent_protocol::ThreadId::new_v7();
    let ctx = CheckContext {
        thread_id: Some(thread),
        call_id: Some("call_1".into()),
        hook: None,
    };
    a.check_with(&env.bash("npm test"), &ctx);
    a.check(&env.bash("curl https://x.example"));
    a.check(&env.bash("ls"));
    let edit = env.edit("edit", "src/a.rs");
    assert_eq!(kind(&a.check_with(&edit, &ctx)), "ask");
    a.record_with(
        &edit,
        &ApprovalDecision::AllowSession {
            rule: "Edit(./src/a.rs)".into(),
        },
        &ctx,
    )
    .unwrap();
    a.check_with(&env.bash("npm install"), &hook(HookPermission::Allow));
    a.check_with(&env.bash("ls"), &hook(HookPermission::Deny));
    assert!(log.last_error().is_none());

    let entries = read_audit(&path).unwrap();
    let summary: Vec<(AuditEvent, &str, Option<&str>, Option<RuleSource>)> = entries
        .iter()
        .map(|e| {
            (
                e.event,
                e.decision.as_str(),
                e.approver.as_deref(),
                e.source,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                AuditEvent::Decision,
                "allow",
                Some("rule"),
                Some(RuleSource::User)
            ),
            (
                AuditEvent::Decision,
                "deny",
                Some("policy"),
                Some(RuleSource::Org)
            ),
            (AuditEvent::Decision, "allow", Some("mode"), None),
            (AuditEvent::Decision, "ask", None, None),
            (AuditEvent::Answer, "allow_session", Some("user"), None),
            (AuditEvent::Decision, "allow", Some("hook"), None),
            (AuditEvent::Decision, "deny", Some("hook"), None),
        ]
    );
    assert_eq!(entries[0].thread, Some(thread));
    assert_eq!(entries[0].call_id.as_deref(), Some("call_1"));
    assert_eq!(entries[0].time, "2026-12-29T10:04:05.123Z");
    assert_eq!(entries[0].target, "run npm test");
    assert_eq!(entries[0].rule.as_deref(), Some("Bash(npm test:*)"));
    assert_eq!(entries[4].rule.as_deref(), Some("Edit(./src/a.rs)"));
    assert_eq!(entries[5].hooks, ["./check.sh"]);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("SECRET FILE TEXT"),
        "inputs are never written"
    );
    assert_eq!(text.lines().count(), 7);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // The wrapper passes everything else through.
    assert_eq!(a.mode(), PermissionMode::Default);
    a.set_mode(PermissionMode::Plan).unwrap();
    assert_eq!(a.available_modes().len(), 4);
    assert!(a.mode_refusal(PermissionMode::Auto).is_some());
    assert!(!a.rules().is_empty());
}

#[test]
fn a_failed_audit_write_is_remembered_and_changes_nothing() {
    let env = Env::new();
    let blocker = env.root.join("not-a-dir");
    std::fs::write(&blocker, "x").unwrap();
    let log = Arc::new(AuditLog::new(&blocker.join("audit.jsonl")));
    let a = Audited::new(
        Arc::new(env.engine(&[], EnginePolicy::default())),
        Arc::clone(&log),
    );
    assert_eq!(kind(&a.check(&env.bash("ls"))), "allow");
    assert!(log.last_error().unwrap().contains("audit.jsonl"));
    assert!(
        read_audit(Path::new("/nonexistent/audit.jsonl"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn permissions_config_defaults_audit_on_and_auto_off() {
    let c = PermissionsConfig::default();
    assert!(c.audit && !c.auto_mode);
    let parsed: PermissionsConfig = serde_json::from_str(r#"{"auto_mode": true}"#).unwrap();
    assert!(parsed.audit && parsed.auto_mode);
    assert!(serde_json::from_str::<PermissionsConfig>(r#"{"audits": true}"#).is_err());
}

#[test]
fn rule_sources_map_from_settings_sources() {
    assert_eq!(RuleSource::from(S::Managed), RuleSource::Managed);
    assert_eq!(RuleSource::from(S::Org), RuleSource::Org);
    assert_eq!(RuleSource::from(S::CliFlag), RuleSource::CliFlag);
    assert_eq!(RuleSource::from(S::Local), RuleSource::Local);
    assert_eq!(RuleSource::from(S::Project), RuleSource::Project);
    assert_eq!(RuleSource::from(S::User), RuleSource::User);
    assert_eq!(RuleSource::Managed.label(), "managed settings");
}
