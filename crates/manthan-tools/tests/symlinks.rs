//! Paths that go through symlinks: the permission target names where the call really lands,
//! and writes replace the file atomically, keeping its permissions.

#![cfg(unix)]

mod common;

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;

use common::{Project, run};
use manthan_tools::edit::EditTool;
use manthan_tools::glob::GlobTool;
use manthan_tools::grep::GrepTool;
use manthan_tools::read::ReadTool;
use manthan_tools::write::WriteTool;
use manthan_tools::{PathAccess, PermissionTarget, Tool};
use serde_json::json;

fn target_paths(tool: &dyn Tool, project: &Project, input: &serde_json::Value) -> Vec<PathBuf> {
    match tool.permission_target(input, &project.ctx).unwrap() {
        PermissionTarget::Paths { paths, .. } => paths,
        other => panic!("{other:?}"),
    }
}

/// A project with `link` → an outside file and `dir` → an outside directory.
fn linked() -> (Project, tempfile::TempDir, PathBuf) {
    let project = Project::new();
    let outside = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(outside.path()).unwrap();
    std::fs::write(real.join("secret.txt"), "top secret\n").unwrap();
    symlink(real.join("secret.txt"), project.path("link")).unwrap();
    symlink(&real, project.path("dir")).unwrap();
    symlink(real.join("missing.txt"), project.path("dangling")).unwrap();
    (project, outside, real)
}

#[test]
fn targets_name_the_resolved_path_of_a_symlink() {
    let (project, _outside, real) = linked();
    let cases: [(&dyn Tool, serde_json::Value, PathBuf, PathBuf); 6] = [
        (
            &ReadTool::default(),
            json!({"path": "link"}),
            project.path("link"),
            real.join("secret.txt"),
        ),
        (
            &ReadTool::default(),
            json!({"path": "dir/secret.txt"}),
            project.path("dir/secret.txt"),
            real.join("secret.txt"),
        ),
        (
            &WriteTool::default(),
            json!({"path": "dir/new.txt", "content": ""}),
            project.path("dir/new.txt"),
            real.join("new.txt"),
        ),
        (
            &EditTool::default(),
            json!({"path": "dangling", "old_string": "", "new_string": "x"}),
            project.path("dangling"),
            real.join("missing.txt"),
        ),
        (
            &GrepTool,
            json!({"pattern": "x", "path": "dir"}),
            project.path("dir"),
            real.clone(),
        ),
        (
            &GlobTool,
            json!({"pattern": "*", "path": "dir"}),
            project.path("dir"),
            real.clone(),
        ),
    ];
    for (tool, input, lexical, resolved) in cases {
        assert_eq!(
            target_paths(tool, &project, &input),
            vec![lexical, resolved],
            "{} {input}",
            tool.name()
        );
    }
    // A plain path inside the project is one path.
    project.write("plain.txt", "x");
    assert_eq!(
        target_paths(
            &ReadTool::default(),
            &project,
            &json!({"path": "plain.txt"})
        ),
        vec![project.path("plain.txt")]
    );
    let access = match WriteTool::default()
        .permission_target(&json!({"path": "dir/x", "content": ""}), &project.ctx)
        .unwrap()
    {
        PermissionTarget::Paths { access, .. } => access,
        other => panic!("{other:?}"),
    };
    assert_eq!(access, PathAccess::Write);
}

#[tokio::test]
async fn writing_through_a_symlink_keeps_the_link() {
    let (project, _outside, real) = linked();
    let out = run(
        &WriteTool::default(),
        &project,
        json!({"path": "link", "content": "new\n"}),
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(
        std::fs::symlink_metadata(project.path("link"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_to_string(real.join("secret.txt")).unwrap(),
        "new\n"
    );
}

#[tokio::test]
async fn edit_and_write_keep_the_file_mode() {
    let project = Project::new();
    project.write("run.sh", "echo old\n");
    std::fs::set_permissions(
        project.path("run.sh"),
        std::fs::Permissions::from_mode(0o750),
    )
    .unwrap();
    let out = run(
        &EditTool::default(),
        &project,
        json!({"path": "run.sh", "old_string": "old", "new_string": "new"}),
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    let mode = std::fs::metadata(project.path("run.sh"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o750);
    run(
        &WriteTool::default(),
        &project,
        json!({"path": "run.sh", "content": "echo w\n"}),
    )
    .await;
    let mode = std::fs::metadata(project.path("run.sh"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o750);
    // The file was replaced, not rewritten in place: no temp file is left behind.
    let names: Vec<String> = std::fs::read_dir(project.root())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["run.sh".to_owned()]);
}

#[tokio::test]
async fn read_refuses_fifos_instead_of_hanging() {
    let project = Project::new();
    let status = std::process::Command::new("mkfifo")
        .arg(project.path("pipe"))
        .status()
        .unwrap();
    assert!(status.success());
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        run(&ReadTool::default(), &project, json!({"path": "pipe"})),
    )
    .await
    .expect("read hung on a FIFO");
    assert!(out.is_error);
    assert!(
        out.content.contains("not a regular file"),
        "{}",
        out.content
    );
}

#[tokio::test]
async fn a_spill_handle_never_follows_a_symlink() {
    let (project, _outside, real) = linked();
    std::fs::create_dir_all(&project.ctx.spill_dir).unwrap();
    symlink(
        real.join("secret.txt"),
        project.ctx.spill_dir.join("planted.txt"),
    )
    .unwrap();
    let tool = ReadTool::default();
    let out = run(&tool, &project, json!({"handle": "planted"})).await;
    assert!(out.is_error, "{}", out.content);
    assert!(!out.content.contains("top secret"), "{}", out.content);
}
