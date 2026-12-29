//! The `lsp` and `lsp_rename` tools against the fake language server in `tests/fake/lsp.rs`,
//! and against rust-analyzer when it is installed.

use std::sync::Arc;

use manthan_agent_protocol::{ApprovalDetail, PathAccess, PermissionTarget};
use manthan_tools::config::LspServerConfig;
use manthan_tools::lsp::{LspRenameTool, LspSessions, LspTool};
use manthan_tools::state::FileState;
use manthan_tools::testing::context;
use manthan_tools::{Tool, ToolContext, ToolsConfig};
use serde_json::json;

const FAKE: &str = env!("CARGO_BIN_EXE_manthan-fake-lsp");

fn ctx_with(root: &std::path::Path, command: Vec<String>, timeout: u64) -> ToolContext {
    let mut ctx = context(root.to_path_buf());
    let mut config = ToolsConfig {
        lsp: true,
        lsp_timeout_secs: timeout,
        ..ToolsConfig::default()
    };
    config.lsp_servers.insert(
        "fake".into(),
        LspServerConfig {
            command,
            extensions: vec!["fk".into()],
            initialization_options: Some(json!({"a": 1})),
        },
    );
    ctx.config = Arc::new(config);
    ctx
}

fn project() -> (tempfile::TempDir, ToolContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(
        root.join("main.fk"),
        "fn helper\nlet x = helper + 1 ERROR\nWARN héllo helper\n",
    )
    .unwrap();
    std::fs::write(root.join("notes.txt"), "x").unwrap();
    let ctx = ctx_with(&root, vec![FAKE.to_owned()], 10);
    (dir, ctx)
}

#[tokio::test]
async fn diagnostics_definition_and_references() {
    let (_dir, ctx) = project();
    let sessions = Arc::new(LspSessions::default());
    let tool = LspTool::new(Arc::clone(&sessions));
    let out = tool
        .run(
            json!({"operation": "diagnostics", "path": "main.fk"}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        out.content,
        "2 diagnostics in main.fk:\n2:20 error [fake]: found ERROR\n3:1 warning [fake]: found WARN\n",
        "{out:?}"
    );
    let out = tool
        .run(
            json!({"operation": "definition", "path": "main.fk", "line": 2, "column": 10}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "main.fk:1:4: fn helper\n");
    // Column 12 counts characters: `é` is one column, not two UTF-16 units or bytes.
    let out = tool
        .run(
            json!({"operation": "references", "path": "main.fk", "line": 3, "column": 12}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        out.content,
        "main.fk:1:4: fn helper\nmain.fk:2:9: let x = helper + 1 ERROR\nmain.fk:3:12: WARN héllo helper\n"
    );
    let out = tool
        .run(
            json!({"operation": "definition", "path": "main.fk", "line": 2, "column": 7}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert!(
        !out.is_error && out.content.contains("found no definition"),
        "{}",
        out.content
    );
    // A changed file is sent again, and diagnostics follow the change.
    std::fs::write(ctx.project_root.join("main.fk"), "fn helper\n").unwrap();
    let out = tool
        .run(
            json!({"operation": "diagnostics", "path": "main.fk"}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "No diagnostics in main.fk.");
    sessions.shutdown().await;
}

#[tokio::test]
async fn model_errors() {
    let (_dir, ctx) = project();
    let tool = LspTool::new(Arc::default());
    for (input, want) in [
        (
            json!({"operation": "diagnostics", "path": "notes.txt"}),
            "No language server is configured for `.txt`",
        ),
        (
            json!({"operation": "diagnostics", "path": "gone.fk"}),
            "gone.fk does not exist",
        ),
        (
            json!({"operation": "definition", "path": "main.fk"}),
            "need `line` and `column`",
        ),
        (
            json!({"operation": "references", "path": "main.fk", "line": 40, "column": 1}),
            "Line 40 is past the end",
        ),
    ] {
        let out = tool.run(input, ctx.clone()).await.unwrap();
        assert!(
            out.is_error && out.content.contains(want),
            "{want}: {}",
            out.content
        );
    }
    assert!(
        tool.run(
            json!({"operation": "hover", "path": "main.fk"}),
            ctx.clone()
        )
        .await
        .is_err()
    );
    let target = tool
        .permission_target(
            &json!({"operation": "diagnostics", "path": "main.fk"}),
            &ctx,
        )
        .unwrap();
    assert!(matches!(
        target,
        PermissionTarget::Paths {
            access: PathAccess::Read,
            ..
        }
    ));
    let missing = ctx_with(&ctx.project_root, vec!["/nonexistent/lsp-server".into()], 5);
    let tool = LspTool::new(Arc::default());
    let out = tool
        .run(
            json!({"operation": "diagnostics", "path": "main.fk"}),
            missing,
        )
        .await
        .unwrap();
    assert!(
        out.is_error && out.content.contains("did not start"),
        "{}",
        out.content
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_silent_server_times_out_and_a_crashed_one_is_restarted() {
    let (_dir, ctx) = project();
    let silent = ctx_with(
        &ctx.project_root,
        vec!["env".into(), "FAKE_LSP_MODE=silent".into(), FAKE.into()],
        1,
    );
    let tool = LspTool::new(Arc::default());
    let out = tool
        .run(
            json!({"operation": "definition", "path": "main.fk", "line": 1, "column": 4}),
            silent,
        )
        .await
        .unwrap();
    assert!(
        out.is_error && out.content.contains("did not answer within"),
        "{}",
        out.content
    );

    let crash = ctx_with(
        &ctx.project_root,
        vec!["env".into(), "FAKE_LSP_MODE=crash".into(), FAKE.into()],
        5,
    );
    let sessions = Arc::new(LspSessions::default());
    let tool = LspTool::new(Arc::clone(&sessions));
    let out = tool
        .run(
            json!({"operation": "definition", "path": "main.fk", "line": 1, "column": 4}),
            crash.clone(),
        )
        .await
        .unwrap();
    assert!(
        out.is_error && out.content.contains("not running"),
        "{}",
        out.content
    );
    // The next call starts a new server (which crashes again, but is started).
    let out = tool
        .run(
            json!({"operation": "diagnostics", "path": "main.fk"}),
            crash,
        )
        .await
        .unwrap();
    assert!(
        out.content.contains("diagnostics") || out.content.contains("not running"),
        "{}",
        out.content
    );
}

#[tokio::test]
async fn rename_previews_a_diff_and_writes_every_file() {
    let (_dir, ctx) = project();
    std::fs::write(ctx.project_root.join("other.fk"), "use helper\n").unwrap();
    let sessions = Arc::new(LspSessions::default());
    let lsp = LspTool::new(Arc::clone(&sessions));
    // Open the second file so the fake server knows it.
    lsp.run(
        json!({"operation": "diagnostics", "path": "other.fk"}),
        ctx.clone(),
    )
    .await
    .unwrap();
    let rename = LspRenameTool::new(Arc::clone(&sessions), Arc::new(FileState::default()));
    let input = json!({"path": "main.fk", "line": 1, "column": 5, "new_name": "assist"});
    match rename.permission_target(&input, &ctx).unwrap() {
        PermissionTarget::Paths { paths, access } => {
            assert_eq!(access, PathAccess::Write);
            assert!(paths.contains(&ctx.project_root) && paths[0].ends_with("main.fk"));
        }
        other => panic!("{other:?}"),
    }
    let Some(ApprovalDetail::FileChange { diff, .. }) = rename.preview(&input, &ctx).await.unwrap()
    else {
        panic!("no diff")
    };
    assert!(
        diff.contains("-fn helper") && diff.contains("+fn assist") && diff.contains("+use assist"),
        "{diff}"
    );
    assert_eq!(
        std::fs::read_to_string(ctx.project_root.join("main.fk")).unwrap(),
        "fn helper\nlet x = helper + 1 ERROR\nWARN héllo helper\n",
        "preview writes nothing"
    );
    let out = rename.run(input, ctx.clone()).await.unwrap();
    assert!(
        !out.is_error && out.content.starts_with("Renamed to `assist` in 2 files"),
        "{}",
        out.content
    );
    assert_eq!(
        std::fs::read_to_string(ctx.project_root.join("main.fk")).unwrap(),
        "fn assist\nlet x = assist + 1 ERROR\nWARN héllo assist\n"
    );
    assert_eq!(
        std::fs::read_to_string(ctx.project_root.join("other.fk")).unwrap(),
        "use assist\n"
    );
    // The server saw the new text: the definition of the new name is found.
    let out = lsp
        .run(
            json!({"operation": "definition", "path": "other.fk", "line": 1, "column": 6}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "main.fk:1:4: fn assist\n");
    for (input, want) in [
        (
            json!({"path": "main.fk", "line": 1, "column": 5, "new_name": "boom"}),
            "cannot rename to boom",
        ),
        (
            json!({"path": "main.fk", "line": 1, "column": 5, "new_name": "two words"}),
            "one identifier",
        ),
        (
            json!({"path": "main.fk", "line": 1, "column": 3, "new_name": "x"}),
            "nothing to rename",
        ),
    ] {
        let out = rename.run(input, ctx.clone()).await.unwrap();
        assert!(
            out.is_error && out.content.contains(want),
            "{want}: {}",
            out.content
        );
    }
    sessions.shutdown().await;
}

/// The same client against a real server, when rust-analyzer is on `PATH` (nothing is installed).
#[tokio::test]
async fn rust_analyzer_when_installed() {
    let Ok(found) = std::process::Command::new("rust-analyzer")
        .arg("--version")
        .output()
    else {
        eprintln!("rust-analyzer is not installed; skipped");
        return;
    };
    if !found.status.success() {
        eprintln!("rust-analyzer does not run here; skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "pub fn helper() -> u32 { 1 }\npub fn user() -> u32 { helper() }\n",
    )
    .unwrap();
    let mut ctx = context(root);
    let mut config = ToolsConfig {
        lsp: true,
        lsp_timeout_secs: 60,
        ..ToolsConfig::default()
    };
    config.lsp_servers.insert(
        "rust".into(),
        LspServerConfig {
            command: vec!["rust-analyzer".into()],
            extensions: vec!["rs".into()],
            initialization_options: None,
        },
    );
    ctx.config = Arc::new(config);
    let sessions = Arc::new(LspSessions::default());
    let tool = LspTool::new(Arc::clone(&sessions));
    // rust-analyzer answers once it has loaded the project; retry for a while.
    let mut last = String::new();
    for _ in 0..30 {
        let out = tool
            .run(
                json!({"operation": "definition", "path": "src/lib.rs", "line": 2, "column": 25}),
                ctx.clone(),
            )
            .await
            .unwrap();
        last = out.content;
        if last.starts_with("src/lib.rs:1:8:") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    sessions.shutdown().await;
    assert!(last.starts_with("src/lib.rs:1:8: pub fn helper"), "{last}");
}
