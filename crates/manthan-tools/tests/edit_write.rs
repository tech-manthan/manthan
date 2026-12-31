//! Golden tests for `edit` and `write`, including the tricky edit cases.

mod common;

use std::sync::Arc;

use common::{Project, golden, record, run};
use manthan_agent_protocol::ApprovalDetail;
use manthan_tools::edit::EditTool;
use manthan_tools::read::ReadTool;
use manthan_tools::state::FileState;
use manthan_tools::write::WriteTool;
use manthan_tools::{PathAccess, PermissionTarget, Tool, ToolKind, ToolsConfig};
use serde_json::json;

/// File content with `\r` made visible.
fn visible(project: &Project, rel: &str) -> String {
    match std::fs::read(project.path(rel)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).replace('\r', "\\r"),
        Err(_) => "<missing>".to_owned(),
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // a table of cases
async fn edit_golden_cases() {
    // (name, file content or None for missing, input)
    let cases: Vec<(&str, Option<&[u8]>, serde_json::Value)> = vec![
        (
            "edit_unique",
            Some(b"fn a() {}\nfn b() {}\n"),
            json!({"path": "f.rs", "old_string": "fn b() {}", "new_string": "fn b() { a(); }"}),
        ),
        (
            "edit_non_unique",
            Some(b"x = 1\ny = 2\nx = 1\n"),
            json!({"path": "f.rs", "old_string": "x = 1", "new_string": "x = 3"}),
        ),
        (
            "edit_replace_all",
            Some(b"x = 1\ny = 2\nx = 1\n"),
            json!({"path": "f.rs", "old_string": "x = 1", "new_string": "x = 3", "replace_all": true}),
        ),
        (
            "edit_multiline",
            Some(b"a\nb\nc\nd\n"),
            json!({"path": "f.rs", "old_string": "b\nc\n", "new_string": "B\nC\nC2\n"}),
        ),
        (
            "edit_delete",
            Some(b"keep\ndrop me\nkeep too\n"),
            json!({"path": "f.rs", "old_string": "drop me\n", "new_string": ""}),
        ),
        (
            "edit_tabs_exact",
            Some(b"fn f() {\n\tlet x = 1;\n}\n"),
            json!({"path": "f.rs", "old_string": "\tlet x = 1;", "new_string": "\tlet x = 2;"}),
        ),
        (
            "edit_tabs_vs_spaces",
            Some(b"fn f() {\n\tlet x = 1;\n\tlet y = 2;\n}\n"),
            json!({"path": "f.rs", "old_string": "    let x = 1;\n    let y = 2;", "new_string": "    let x = 3;"}),
        ),
        (
            "edit_line_number_prefix",
            Some(b"alpha\nbeta\n"),
            json!({"path": "f.rs", "old_string": "     2\tbeta", "new_string": "gamma"}),
        ),
        (
            "edit_close_match",
            Some(b"'use strict';\n\nconst text = process.argv[2] ?? '';\nconsole.log(count(text));\n"),
            json!({"path": "f.rs", "old_string": "const text = process.argv[2] ?? ''\nconsole.log(count(text));", "new_string": "x"}),
        ),
        (
            "edit_not_found",
            Some(b"alpha\nbeta\n"),
            json!({"path": "f.rs", "old_string": "delta", "new_string": "gamma"}),
        ),
        (
            "edit_crlf_lf_input",
            Some(b"one\r\ntwo\r\nthree\r\n"),
            json!({"path": "f.rs", "old_string": "one\ntwo\n", "new_string": "uno\ndos\n"}),
        ),
        (
            "edit_crlf_exact",
            Some(b"one\r\ntwo\r\n"),
            json!({"path": "f.rs", "old_string": "two\r\n", "new_string": "deux\r\n"}),
        ),
        (
            "edit_crlf_single_line",
            Some(b"one\r\ntwo\r\n"),
            json!({"path": "f.rs", "old_string": "two", "new_string": "2"}),
        ),
        (
            "edit_unicode",
            Some("café ✓\n日本語のテキスト\nemoji 🎉 end\n".as_bytes()),
            json!({"path": "f.rs", "old_string": "日本語", "new_string": "中文"}),
        ),
        (
            "edit_unicode_emoji",
            Some("emoji 🎉 end\n".as_bytes()),
            json!({"path": "f.rs", "old_string": "🎉", "new_string": "🚀🚀"}),
        ),
        (
            "edit_identical",
            Some(b"same\n"),
            json!({"path": "f.rs", "old_string": "same", "new_string": "same"}),
        ),
        (
            "edit_missing_file",
            None,
            json!({"path": "nope.rs", "old_string": "a", "new_string": "b"}),
        ),
        (
            "edit_create_with_empty_old",
            None,
            json!({"path": "new/dir/f.rs", "old_string": "", "new_string": "hello\n"}),
        ),
        (
            "edit_empty_old_on_nonempty",
            Some(b"content\n"),
            json!({"path": "f.rs", "old_string": "", "new_string": "x"}),
        ),
        (
            "edit_fill_empty_file",
            Some(b""),
            json!({"path": "f.rs", "old_string": "", "new_string": "first line\n"}),
        ),
        (
            "edit_empty_file_nonempty_old",
            Some(b""),
            json!({"path": "f.rs", "old_string": "x", "new_string": "y"}),
        ),
        (
            "edit_binary",
            Some(&[0u8, 1, 2, b'a']),
            json!({"path": "f.rs", "old_string": "a", "new_string": "b"}),
        ),
        (
            "edit_invalid_utf8",
            Some(b"caf\xe9\n"),
            json!({"path": "f.rs", "old_string": "caf", "new_string": "tea"}),
        ),
        (
            "edit_directory",
            None,
            json!({"path": "sub", "old_string": "a", "new_string": "b"}),
        ),
    ];
    for (name, content, input) in cases {
        let project = Project::new();
        if let Some(c) = content {
            project.write("f.rs", c);
        }
        if name == "edit_directory" {
            std::fs::create_dir_all(project.path("sub")).unwrap();
        }
        let out = run(&EditTool::default(), &project, input.clone()).await;
        let file = input["path"].as_str().unwrap();
        let file_state = if name == "edit_directory" {
            "<directory>".to_owned()
        } else {
            visible(&project, file)
        };
        golden(
            name,
            &format!(
                "{}\n--- file after ---\n{file_state}",
                record(&project, &input, &out)
            ),
        );
    }
}

#[tokio::test]
async fn edit_refuses_a_file_changed_since_read() {
    let project = Project::new();
    project.write("f.rs", "v1\n");
    let files = Arc::new(FileState::default());
    let read = ReadTool::new(Arc::clone(&files));
    let edit = EditTool::new(Arc::clone(&files));
    run(&read, &project, json!({"path": "f.rs"})).await;
    // Someone else changes the file (different length, so the stamp differs on any clock).
    project.write("f.rs", "v2 changed\n");
    let input = json!({"path": "f.rs", "old_string": "v2", "new_string": "v3"});
    let out = run(&edit, &project, input.clone()).await;
    golden("edit_changed_since_read", &record(&project, &input, &out));
    assert_eq!(project.read("f.rs"), "v2 changed\n");
    // After reading again the edit goes through, and a second edit needs no new read.
    run(&read, &project, json!({"path": "f.rs"})).await;
    assert!(!run(&edit, &project, input).await.is_error);
    let again = run(
        &edit,
        &project,
        json!({"path": "f.rs", "old_string": "v3", "new_string": "v4"}),
    )
    .await;
    assert!(!again.is_error, "{}", again.content);
    assert_eq!(project.read("f.rs"), "v4 changed\n");
}

#[tokio::test]
async fn changed_file_check_can_be_turned_off() {
    let mut project = Project::new();
    project.ctx.config = Arc::new(ToolsConfig {
        check_file_changed: false,
        ..ToolsConfig::default()
    });
    project.write("f.rs", "v1\n");
    let files = Arc::new(FileState::default());
    run(
        &ReadTool::new(Arc::clone(&files)),
        &project,
        json!({"path": "f.rs"}),
    )
    .await;
    project.write("f.rs", "v2 changed\n");
    let out = run(
        &EditTool::new(files),
        &project,
        json!({"path": "f.rs", "old_string": "v2", "new_string": "v3"}),
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
}

#[tokio::test]
async fn write_golden_cases() {
    let project = Project::new();
    let tool = WriteTool::default();
    let mut log = String::new();
    project.write("old.txt", "a\nb\n");
    std::fs::create_dir_all(project.path("adir")).unwrap();
    for input in [
        json!({"path": "new.txt", "content": "hello\nworld\n"}),
        json!({"path": "nested/deep/x.rs", "content": "fn main() {}\n"}),
        json!({"file_path": "old.txt", "content": "replaced\n"}),
        json!({"path": "adir", "content": "x"}),
        json!({"path": "crlf.txt", "content": "a\r\nb\r\n"}),
        json!({"path": "empty.txt", "content": ""}),
    ] {
        let out = run(&tool, &project, input.clone()).await;
        log.push_str(&record(&project, &input, &out));
        log.push_str("\n\n");
    }
    golden("write_cases", &log);
    assert_eq!(project.read("new.txt"), "hello\nworld\n");
    assert_eq!(project.read("nested/deep/x.rs"), "fn main() {}\n");
    assert_eq!(project.read("old.txt"), "replaced\n");
    assert_eq!(
        std::fs::read(project.path("crlf.txt")).unwrap(),
        b"a\r\nb\r\n"
    );
}

#[tokio::test]
async fn write_refuses_a_file_changed_since_read() {
    let project = Project::new();
    project.write("f.txt", "v1\n");
    let files = Arc::new(FileState::default());
    run(
        &ReadTool::new(Arc::clone(&files)),
        &project,
        json!({"path": "f.txt"}),
    )
    .await;
    project.write("f.txt", "someone else\n");
    let out = run(
        &WriteTool::new(files),
        &project,
        json!({"path": "f.txt", "content": "mine\n"}),
    )
    .await;
    assert!(out.is_error);
    assert!(out.content.contains("changed on disk"), "{}", out.content);
    assert_eq!(project.read("f.txt"), "someone else\n");
}

#[tokio::test]
async fn previews_are_unified_diffs() {
    let project = Project::new();
    project.write("f.rs", "a\nb\nc\n");
    let edit = EditTool::default();
    let detail = edit
        .preview(
            &json!({"path": "f.rs", "old_string": "b", "new_string": "B"}),
            &project.ctx,
        )
        .await
        .unwrap();
    let Some(ApprovalDetail::FileChange { path, diff }) = detail else {
        panic!("{detail:?}")
    };
    assert_eq!(path, project.path("f.rs"));
    golden("edit_preview_diff", &diff);
    // A failing edit has no diff to show; the file is untouched.
    let none = edit
        .preview(
            &json!({"path": "f.rs", "old_string": "zzz", "new_string": "B"}),
            &project.ctx,
        )
        .await
        .unwrap();
    assert!(none.is_none());
    assert_eq!(project.read("f.rs"), "a\nb\nc\n");

    let write = WriteTool::default();
    let detail = write
        .preview(&json!({"path": "n.txt", "content": "new\n"}), &project.ctx)
        .await
        .unwrap();
    let Some(ApprovalDetail::FileChange { diff, .. }) = detail else {
        panic!("{detail:?}")
    };
    golden("write_preview_new_file", &diff);
}

#[test]
fn edit_and_write_target_written_paths() {
    let project = Project::new();
    for tool in [&EditTool::default() as &dyn Tool, &WriteTool::default()] {
        assert_eq!(tool.kind(), ToolKind::Edit);
        assert!(!tool.is_read_only());
        let target = tool
            .permission_target(
                &json!({"path": "a/../b.txt", "content": "", "old_string": "", "new_string": ""}),
                &project.ctx,
            )
            .unwrap();
        assert_eq!(
            target,
            PermissionTarget::Paths {
                paths: vec![project.path("b.txt")],
                access: PathAccess::Write
            }
        );
        assert!(
            tool.permission_target(&json!({"nope": 1}), &project.ctx)
                .is_err()
        );
    }
}

#[tokio::test]
async fn overlapping_matches_are_not_unique() {
    let project = Project::new();
    project.write("o.txt", "aaa\n");
    let out = run(
        &EditTool::default(),
        &project,
        json!({"path": "o.txt", "old_string": "aa", "new_string": "b"}),
    )
    .await;
    assert!(out.is_error, "{}", out.content);
    assert!(out.content.contains("overlapping"), "{}", out.content);
    assert_eq!(project.read("o.txt"), "aaa\n");
}
