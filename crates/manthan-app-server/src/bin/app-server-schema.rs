//! `app-server-schema`: writes the app-server's JSON Schema and the TypeScript, Kotlin and Python
//! types generated from it into the repository, or checks that the committed files are current.
//!
//! ```text
//! app-server-schema [--root <repo>]            write every file
//! app-server-schema [--root <repo>] --check    exit 1 if a committed file differs
//! app-server-schema --emit schema|ts|kotlin|py print one file on stdout
//! ```

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use manthan_app_server::codegen;

fn usage() -> ExitCode {
    eprintln!(
        "usage: app-server-schema [--root <repo>] [--check]\n       app-server-schema --emit schema|ts|kotlin|py"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut check = false;
    let mut emit = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--root" => match args.next() {
                Some(r) => root = PathBuf::from(r),
                None => return usage(),
            },
            "--emit" => match args.next() {
                Some(e) => emit = Some(e),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    let files = match codegen::files() {
        Ok(files) => files,
        Err(e) => {
            eprintln!("app-server-schema: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(which) = emit {
        let path = match which.as_str() {
            "schema" => manthan_app_server::schema::SCHEMA_PATH,
            "ts" => codegen::TYPESCRIPT_PATH,
            "kotlin" => codegen::KOTLIN_PATH,
            "py" => codegen::PYTHON_PATH,
            _ => return usage(),
        };
        let text = files
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, t)| t.as_str())
            .unwrap_or_default();
        print!("{text}");
        return ExitCode::SUCCESS;
    }
    if check {
        let stale = codegen::stale(&root, &files);
        if stale.is_empty() {
            println!("app-server schema and generated types are current");
            return ExitCode::SUCCESS;
        }
        for path in &stale {
            eprintln!("stale: {path}");
        }
        eprintln!("run `just app-server-schema` and commit the result");
        return ExitCode::FAILURE;
    }
    for (path, text) in &files {
        if let Err(e) = write(&root.join(path), text) {
            eprintln!("app-server-schema: {path}: {e}");
            return ExitCode::FAILURE;
        }
        println!("wrote {path}");
    }
    ExitCode::SUCCESS
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}
