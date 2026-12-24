//! Golden tests for `glob` and `grep`.

mod common;

use std::sync::Arc;

use common::{Project, golden, record, run};
use manthan_tools::glob::GlobTool;
use manthan_tools::grep::GrepTool;
use manthan_tools::{PathAccess, PermissionTarget, Tool, ToolsConfig};
use serde_json::json;

fn tree() -> Project {
    let p = Project::new();
    p.write("Cargo.toml", "[package]\nname = \"demo\"\n");
    p.write(
        "src/main.rs",
        "fn main() {\n    println!(\"hello\");\n    helper();\n}\n",
    );
    p.write(
        "src/lib.rs",
        "pub fn helper() {\n    // TODO: tidy\n}\n\npub fn Helper2() {}\n",
    );
    p.write("src/nested/deep.rs", "// todo later\nconst X: u8 = 1;\n");
    p.write("docs/notes.md", "# Notes\nhelper docs (see main.rs)\n");
    p.write(".gitignore", "target/\n*.log\n");
    p.write("target/debug/out.rs", "fn helper() {}\n");
    p.write("build.log", "helper log\n");
    p.write(".hidden/secret.rs", "fn helper() {}\n");
    p.write(
        "bin.dat",
        [0u8, 159, 146, 150, b'h', b'e', b'l', b'p', b'e', b'r'],
    );
    p
}

#[tokio::test]
async fn glob_golden_cases() {
    let project = tree();
    let tool = GlobTool;
    let mut log = String::new();
    for input in [
        json!({"pattern": "**/*.rs"}),
        json!({"pattern": "*.rs"}),
        json!({"pattern": "src/*.rs"}),
        json!({"pattern": "*.{toml,md}"}),
        json!({"pattern": "*.rs", "path": "src/nested"}),
        json!({"pattern": "*.py"}),
        json!({"pattern": "[unclosed"}),
        json!({"pattern": "*", "path": "missing"}),
    ] {
        let out = run(&tool, &project, input.clone()).await;
        log.push_str(&record(&project, &input, &out));
        log.push_str("\n\n");
    }
    golden("glob_cases", &log);
}

#[tokio::test]
async fn glob_caps_results() {
    let mut project = tree();
    project.ctx.config = Arc::new(ToolsConfig {
        max_results: 2,
        ..ToolsConfig::default()
    });
    let input = json!({"pattern": "**/*.rs"});
    let out = run(&GlobTool, &project, input.clone()).await;
    golden("glob_capped", &record(&project, &input, &out));
}

#[tokio::test]
async fn grep_golden_cases() {
    let project = tree();
    let tool = GrepTool;
    let mut log = String::new();
    for input in [
        json!({"pattern": "helper"}),
        json!({"pattern": "todo", "case_insensitive": true}),
        json!({"pattern": "helper", "output_mode": "files_with_matches"}),
        json!({"pattern": "helper", "output_mode": "count"}),
        json!({"pattern": "helper", "glob": "*.md"}),
        json!({"pattern": "fn", "path": "src/lib.rs"}),
        json!({"pattern": "TODO", "context": 1}),
        json!({"pattern": "println!(", "literal": true}),
        json!({"pattern": "println!("}),
        json!({"pattern": "nothing-matches-this"}),
        json!({"pattern": "x", "path": "missing"}),
        json!({"pattern": "fn \\w+\\(\\)", "glob": "src/**/*.rs"}),
    ] {
        let out = run(&tool, &project, input.clone()).await;
        log.push_str(&record(&project, &input, &out));
        log.push_str("\n\n");
    }
    golden("grep_cases", &log);
}

#[tokio::test]
async fn large_grep_output_is_spilled() {
    let mut project = Project::new();
    project.ctx.config = Arc::new(ToolsConfig {
        max_output_bytes: 300,
        head_lines: 3,
        tail_lines: 2,
        ..ToolsConfig::default()
    });
    let body = (1..=200)
        .map(|i| format!("match number {i}\n"))
        .collect::<Vec<_>>()
        .concat();
    project.write("big.txt", body);
    let out = run(&GrepTool, &project, json!({"pattern": "match"})).await;
    let t = out.truncation.clone().expect("spilled");
    assert_eq!(t.total_lines, 200);
    assert_eq!(t.omitted_lines, 195);
    assert!(out.content.contains("195 lines omitted"), "{}", out.content);
    assert!(
        out.content
            .contains(&format!("read with handle {}", t.handle))
    );
    assert!(
        out.content.starts_with("big.txt:1:match number 1\n"),
        "{}",
        out.content
    );
    assert!(
        out.content.ends_with("big.txt:200:match number 200"),
        "{}",
        out.content
    );
}

#[test]
fn search_targets_are_the_search_root() {
    let project = tree();
    for tool in [&GlobTool as &dyn Tool, &GrepTool] {
        assert!(tool.is_read_only());
        let target = tool
            .permission_target(&json!({"pattern": "x"}), &project.ctx)
            .unwrap();
        assert_eq!(
            target,
            PermissionTarget::Paths {
                paths: vec![project.root().to_path_buf()],
                access: PathAccess::Read
            }
        );
        let target = tool
            .permission_target(
                &json!({"pattern": "x", "path": "src/./nested"}),
                &project.ctx,
            )
            .unwrap();
        assert_eq!(
            target,
            PermissionTarget::Paths {
                paths: vec![project.path("src/nested")],
                access: PathAccess::Read
            }
        );
    }
}

/// A tree with secrets that hidden-file and gitignore rules do not catch.
fn tree_with_secrets() -> Project {
    let p = Project::new();
    p.write("src/app.rs", "const KEY: &str = \"needle\";\n");
    p.write("certs/server.pem", "needle PRIVATE KEY\n");
    p.write("keys/id_ed25519", "needle ssh key\n");
    p.write("keys/id_rsa.pub", "needle public key\n");
    p.write("config/.env.production", "needle=1\n");
    p.write("Library/Keychains/login.keychain-db", "needle keychain\n");
    p
}

#[tokio::test]
async fn searches_skip_sensitive_files_by_default() {
    let p = tree_with_secrets();
    let out = run(&GrepTool, &p, json!({"pattern": "needle"})).await;
    assert!(out.content.starts_with("src/app.rs:1:"), "{}", out.content);
    for secret in [
        "server.pem",
        "id_ed25519",
        "id_rsa.pub",
        ".env.production",
        "Keychains",
    ] {
        assert!(!out.content.contains(secret), "{secret}: {}", out.content);
    }
    assert!(out.content.contains("sensitive"), "{}", out.content);
    let out = run(&GlobTool, &p, json!({"pattern": "**/*"})).await;
    assert!(out.content.starts_with("src/app.rs\n"), "{}", out.content);
    for secret in ["server.pem", "id_ed25519", "Keychains"] {
        assert!(!out.content.contains(secret), "{secret}: {}", out.content);
    }
}

#[tokio::test]
async fn sensitive_file_skipping_can_be_turned_off() {
    let mut p = tree_with_secrets();
    p.ctx.config = Arc::new(ToolsConfig {
        search_skip_sensitive: false,
        ..ToolsConfig::default()
    });
    let out = run(
        &GrepTool,
        &p,
        json!({"pattern": "needle", "output_mode": "files_with_matches"}),
    )
    .await;
    for file in ["certs/server.pem", "keys/id_ed25519", "src/app.rs"] {
        assert!(out.content.contains(file), "{file}: {}", out.content);
    }
}
