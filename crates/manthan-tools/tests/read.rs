//! Golden tests for `read`.

mod common;

use std::sync::Arc;

use common::{Project, golden, record, run};
use manthan_tools::read::ReadTool;
use manthan_tools::{PathAccess, PermissionTarget, Tool, ToolsConfig};
use serde_json::json;

fn numbered(n: usize) -> String {
    (1..=n)
        .map(|i| format!("line {i}\n"))
        .collect::<Vec<_>>()
        .concat()
}

/// (golden name, files to create, input).
type Case = (
    &'static str,
    Vec<(&'static str, Vec<u8>)>,
    serde_json::Value,
);

#[tokio::test]
async fn read_golden_cases() {
    let cases: Vec<Case> = vec![
        (
            "read_basic",
            vec![("a.txt", b"alpha\nbeta\ngamma\n".to_vec())],
            json!({"path": "a.txt"}),
        ),
        (
            "read_no_trailing_newline",
            vec![("a.txt", b"one\ntwo".to_vec())],
            json!({"path": "a.txt"}),
        ),
        (
            "read_window",
            vec![("n.txt", numbered(50).into_bytes())],
            json!({"path": "n.txt", "offset": 10, "limit": 5}),
        ),
        (
            "read_default_limit",
            vec![("n.txt", numbered(30).into_bytes())],
            json!({"file_path": "n.txt"}),
        ),
        (
            "read_crlf",
            vec![("w.txt", b"first\r\nsecond\r\n".to_vec())],
            json!({"path": "w.txt"}),
        ),
        (
            "read_tabs_unicode",
            vec![(
                "u.rs",
                "fn main() {\n\tlet s = \"héllo wörld ✓ 日本\";\n}\n"
                    .as_bytes()
                    .to_vec(),
            )],
            json!({"path": "./u.rs"}),
        ),
        (
            "read_empty",
            vec![("e.txt", Vec::new())],
            json!({"path": "e.txt"}),
        ),
        (
            "read_missing",
            vec![("Readme.md", b"x".to_vec())],
            json!({"path": "readme.txt"}),
        ),
        (
            "read_directory",
            vec![("sub/x.txt", b"x".to_vec())],
            json!({"path": "sub"}),
        ),
        (
            "read_binary",
            vec![("b.bin", vec![0x89, b'P', b'N', b'G', 0, 1, 2, 3])],
            json!({"path": "b.bin"}),
        ),
        (
            "read_offset_past_end",
            vec![("n.txt", numbered(3).into_bytes())],
            json!({"path": "n.txt", "offset": 9}),
        ),
        (
            "read_long_line",
            vec![("l.txt", format!("{}\nshort\n", "x".repeat(60)).into_bytes())],
            json!({"path": "l.txt"}),
        ),
        (
            "read_invalid_utf8",
            vec![("lat.txt", b"caf\xe9 au lait\n".to_vec())],
            json!({"path": "lat.txt"}),
        ),
        (
            "read_byte_budget",
            vec![("n.txt", numbered(40).into_bytes())],
            json!({"path": "n.txt"}),
        ),
    ];
    for (name, files, input) in cases {
        let mut project = Project::new();
        project.ctx.config = Arc::new(ToolsConfig {
            read_default_lines: 20,
            read_max_line_chars: 40,
            max_output_bytes: if name == "read_byte_budget" {
                100
            } else {
                30_000
            },
            ..ToolsConfig::default()
        });
        for (path, content) in &files {
            project.write(path, content);
        }
        let out = run(&ReadTool::default(), &project, input.clone()).await;
        golden(name, &record(&project, &input, &out));
    }
}

#[tokio::test]
async fn reads_a_spilled_output_by_handle_or_path() {
    let mut project = Project::new();
    project.ctx.config = Arc::new(ToolsConfig {
        max_output_bytes: 50,
        head_lines: 2,
        tail_lines: 1,
        ..ToolsConfig::default()
    });
    let out = manthan_tools::output::finish(numbered(20), false, &project.ctx).unwrap();
    let handle = out.truncation.unwrap().handle;
    let tool = ReadTool::default();
    let by_handle = run(
        &tool,
        &project,
        json!({"handle": handle, "offset": 3, "limit": 2}),
    )
    .await;
    assert!(!by_handle.is_error, "{}", by_handle.content);
    assert!(
        by_handle
            .content
            .starts_with("     3\tline 3\n     4\tline 4\n"),
        "{}",
        by_handle.content
    );
    let by_path = run(&tool, &project, json!({"path": handle, "offset": 20})).await;
    assert!(by_path.content.contains("line 20"), "{}", by_path.content);
    let missing = run(&tool, &project, json!({"handle": "nope"})).await;
    assert!(missing.is_error);
    // A handle needs no path permission.
    let target = tool
        .permission_target(&json!({"handle": handle}), &project.ctx)
        .unwrap();
    assert_eq!(target, PermissionTarget::None);
    // A bad handle is invalid input, not a path outside the spill dir.
    assert!(
        tool.permission_target(&json!({"handle": "../x"}), &project.ctx)
            .is_err()
    );
}

#[tokio::test]
async fn read_target_is_the_absolute_path() {
    let project = Project::new();
    let tool = ReadTool::default();
    let target = tool
        .permission_target(&json!({"path": "src/../lib.rs"}), &project.ctx)
        .unwrap();
    assert_eq!(
        target,
        PermissionTarget::Paths {
            paths: vec![project.path("lib.rs")],
            access: PathAccess::Read
        }
    );
    assert!(tool.is_read_only());
    assert!(tool.permission_target(&json!({}), &project.ctx).is_err());
}

#[tokio::test]
async fn a_huge_line_is_cut_without_reading_it_into_memory() {
    let mut project = Project::new();
    project.ctx.config = std::sync::Arc::new(manthan_tools::ToolsConfig {
        read_max_line_chars: 10,
        ..manthan_tools::ToolsConfig::default()
    });
    project.write("min.js", format!("{}\nnext\n", "x".repeat(100_000)));
    let out = run(&ReadTool::default(), &project, json!({"path": "min.js"})).await;
    assert_eq!(
        out.content,
        "     1\txxxxxxxxxx… [99990 more bytes]\n     2\tnext\n"
    );
}
