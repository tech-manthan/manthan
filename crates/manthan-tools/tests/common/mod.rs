//! Helpers shared by the tool tests: a temp project, a context, golden files.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use manthan_tools::testing::context;
use manthan_tools::{Tool, ToolContext, ToolOutput};

/// A temp project root with a context rooted at it.
pub struct Project {
    pub dir: tempfile::TempDir,
    pub ctx: ToolContext,
}

impl Project {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        // Canonical root, so the paths the shell reports (symlinks resolved) match.
        let root = canonical(dir.path());
        let ctx = context(root);
        Self { dir, ctx }
    }

    pub fn root(&self) -> &Path {
        &self.ctx.project_root
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root().join(rel)
    }

    pub fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        let p = self.path(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, content).unwrap();
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap()
    }

    /// Output text with the temp root replaced by `<root>`.
    pub fn scrub(&self, text: &str) -> String {
        let root = self.root().to_string_lossy().replace('\\', "/");
        text.replace('\\', "/").replace(&root, "<root>")
    }
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Runs `tool` with `input` and returns its output (panics on `ToolError`).
pub async fn run(tool: &dyn Tool, project: &Project, input: serde_json::Value) -> ToolOutput {
    tool.run(input, project.ctx.clone())
        .await
        .unwrap_or_else(|e| panic!("{} failed: {e}", tool.name()))
}

/// Compares `actual` with `tests/golden/<name>.txt`; `UPDATE_GOLDEN=1` rewrites the file.
pub fn golden(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "missing golden file {}; run with UPDATE_GOLDEN=1",
            path.display()
        )
    });
    pretty_assertions::assert_eq!(actual, want, "golden {name}");
}

/// A golden record of one call: input, error flag, content.
pub fn record(project: &Project, input: &serde_json::Value, out: &ToolOutput) -> String {
    format!(
        "input: {input}\nis_error: {}\n---\n{}",
        out.is_error,
        project.scrub(&out.content)
    )
}
