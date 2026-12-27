//! `manthan-server doctor`: checks the setup and says how to fix what is wrong.
//!
//! Read-only by design: the database is opened with SQLite `mode=ro` (or a plain read on
//! Postgres), no migration runs, nothing is created, started or stopped. The only programs run
//! are `llama-server --version` and the exposure client's status command. The network checks
//! (public URL, SSE, SMTP) have timeouts, and are skipped with a reason under `--offline` or when
//! they do not apply. The SSE check sends one small chat completion with an API key read from an
//! environment variable or a file; the key is never printed. The SMTP check connects,
//! negotiates TLS and authenticates, but sends no mail. With `files.store = "s3"` the bucket
//! check writes, reads back and deletes one small probe object.
//!
//! Every check yields one or more [`Finding`]s: ok, warn, fail or skip, a one-line detail and,
//! when something is wrong, a one-line fix hint. Any fail makes the command exit non-zero.

mod cluster;
mod local;
mod mail;
mod remote;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::time::Duration;

use manthan_config::{Loaded, Secret};
use serde_json::{Value, json};

use crate::boot::{Error, fail};

pub use local::{ModelInfo, is_login_uid, is_login_user};

/// Every check, in the order they run. `--skip` takes these names.
pub const CHECKS: &[&str] = &[
    "config",
    "files",
    "database",
    "llama-server",
    "models",
    "checksums",
    "memory",
    "disk",
    "listener",
    "cluster",
    "workers",
    "valkey",
    "bucket",
    "exposure",
    "public-url",
    "sse",
    "smtp",
];

/// Default environment variable for the SSE check's API key. `MANTHAN_DOCTOR_*` is reserved for
/// tools, so the config loader ignores it.
pub const API_KEY_ENV: &str = "MANTHAN_DOCTOR_API_KEY";

/// How a check came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Fine.
    Ok,
    /// Works, but look at it.
    Warn,
    /// Broken: the command exits non-zero.
    Fail,
    /// Not run, with the reason in the detail.
    Skip,
}

impl Status {
    /// `ok`, `warn`, `fail` or `skip`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }

    const fn tag(self) -> &'static str {
        match self {
            Self::Ok => "ok  ",
            Self::Warn => "warn",
            Self::Fail => "FAIL",
            Self::Skip => "skip",
        }
    }
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The check's name (one of [`CHECKS`]).
    pub check: &'static str,
    /// The outcome.
    pub status: Status,
    /// What was found.
    pub detail: String,
    /// How to fix it; `None` when nothing needs fixing.
    pub hint: Option<String>,
}

/// What `doctor` was asked to do.
#[derive(Debug, Clone)]
pub struct DoctorOptions {
    /// Print JSON.
    pub json: bool,
    /// Skip network checks.
    pub offline: bool,
    /// Checks not to run.
    pub skip: BTreeSet<String>,
    /// Key for the SSE check.
    pub api_key: Option<Secret<String>>,
    /// Where the key would have come from, for the skip reason.
    pub api_key_source: String,
    /// Model for the SSE check.
    pub model: Option<String>,
    /// Network probes and helper programs.
    pub timeout: Duration,
    /// The whole SSE stream.
    pub sse_timeout: Duration,
}

impl Default for DoctorOptions {
    fn default() -> Self {
        Self {
            json: false,
            offline: false,
            skip: BTreeSet::new(),
            api_key: None,
            api_key_source: format!("${API_KEY_ENV}"),
            model: None,
            timeout: Duration::from_secs(10),
            sse_timeout: Duration::from_secs(120),
        }
    }
}

impl DoctorOptions {
    /// Options from the command line. The key comes from `--api-key-file` (first line) or else
    /// the environment variable `--api-key-env` names.
    ///
    /// # Errors
    /// The key file cannot be read.
    pub fn from_args(
        args: &crate::cli::DoctorArgs,
        env: &BTreeMap<String, String>,
    ) -> Result<Self, Error> {
        let (api_key, api_key_source) = if let Some(file) = &args.api_key_file {
            let text = std::fs::read_to_string(file)
                .map_err(|e| fail(format!("--api-key-file {}: {e}", file.display())))?;
            let key = text.lines().next().unwrap_or_default().trim().to_owned();
            (Some(key), format!("--api-key-file {}", file.display()))
        } else {
            (
                env.get(&args.api_key_env).map(|k| k.trim().to_owned()),
                format!("${}", args.api_key_env),
            )
        };
        Ok(Self {
            json: args.json,
            offline: args.offline,
            skip: args.skip.iter().cloned().collect(),
            api_key: api_key.filter(|k| !k.is_empty()).map(Secret::new),
            api_key_source,
            model: args.model.clone(),
            timeout: Duration::from_secs(args.timeout.max(1)),
            sse_timeout: Duration::from_secs(args.sse_timeout.max(1)),
        })
    }
}

/// Collects findings.
#[derive(Debug, Default)]
pub struct Report {
    /// Everything found so far, in order.
    pub findings: Vec<Finding>,
}

impl Report {
    fn push(&mut self, check: &'static str, status: Status, detail: impl Into<String>) {
        self.findings.push(Finding {
            check,
            status,
            detail: detail.into(),
            hint: None,
        });
    }

    fn ok(&mut self, check: &'static str, detail: impl Into<String>) {
        self.push(check, Status::Ok, detail);
    }

    fn skip(&mut self, check: &'static str, reason: impl Into<String>) {
        self.push(check, Status::Skip, reason);
    }

    fn warn(&mut self, check: &'static str, detail: impl Into<String>, hint: impl Into<String>) {
        self.with_hint(check, Status::Warn, detail, hint);
    }

    fn fail(&mut self, check: &'static str, detail: impl Into<String>, hint: impl Into<String>) {
        self.with_hint(check, Status::Fail, detail, hint);
    }

    fn with_hint(
        &mut self,
        check: &'static str,
        status: Status,
        detail: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.findings.push(Finding {
            check,
            status,
            detail: detail.into(),
            hint: Some(hint.into()),
        });
    }

    /// Any fail.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.findings.iter().any(|f| f.status == Status::Fail)
    }

    fn count(&self, status: Status) -> usize {
        self.findings.iter().filter(|f| f.status == status).count()
    }

    /// The report as JSON: `{ok, summary, checks: [{check, status, detail, hint}]}`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let checks: Vec<Value> = self
            .findings
            .iter()
            .map(|f| {
                json!({
                    "check": f.check,
                    "status": f.status.as_str(),
                    "detail": f.detail,
                    "hint": f.hint,
                })
            })
            .collect();
        json!({
            "ok": !self.failed(),
            "summary": {
                "ok": self.count(Status::Ok),
                "warn": self.count(Status::Warn),
                "fail": self.count(Status::Fail),
                "skip": self.count(Status::Skip),
            },
            "checks": checks,
        })
    }

    /// One line per finding: `[tag] check: detail (fix: hint)`, then a summary line.
    ///
    /// # Errors
    /// Writing fails.
    pub fn write_text(&self, out: &mut dyn Write) -> std::io::Result<()> {
        for f in &self.findings {
            write!(out, "[{}] {}: {}", f.status.tag(), f.check, f.detail)?;
            if let Some(hint) = &f.hint {
                write!(out, " (fix: {hint})")?;
            }
            writeln!(out)?;
        }
        writeln!(
            out,
            "doctor: {} ok, {} warn, {} fail, {} skipped",
            self.count(Status::Ok),
            self.count(Status::Warn),
            self.count(Status::Fail),
            self.count(Status::Skip)
        )
    }
}

/// Runs every check not skipped and returns the findings.
pub async fn run(
    loaded: &Loaded,
    env: &BTreeMap<String, String>,
    options: &DoctorOptions,
) -> Report {
    let mut report = Report::default();
    let wants = |check: &str| !options.skip.contains(check);
    let skipped = |report: &mut Report, check: &'static str| {
        report.skip(check, "skipped with --skip");
    };

    if wants("config") {
        local::config(&mut report, loaded);
    } else {
        skipped(&mut report, "config");
    }
    if wants("files") {
        local::files(&mut report, &loaded.config, env);
    } else {
        skipped(&mut report, "files");
    }
    let state = local::State::open(&mut report, loaded, env, wants("database")).await;
    if !wants("database") {
        skipped(&mut report, "database");
    }
    macro_rules! step {
        ($name:literal, $run:expr) => {
            if wants($name) {
                $run;
            } else {
                skipped(&mut report, $name);
            }
        };
    }
    step!(
        "llama-server",
        local::llama_server(&mut report, loaded, &state, options, env).await
    );
    step!("models", local::model_files(&mut report, loaded, &state));
    step!(
        "checksums",
        local::checksums(&mut report, loaded, &state).await
    );
    step!("memory", local::memory(&mut report, &state, options).await);
    step!("disk", local::disk(&mut report, loaded, &state));
    step!(
        "listener",
        local::listener(&mut report, loaded, options).await
    );
    step!("cluster", cluster::settings(&mut report, loaded));
    step!("workers", cluster::workers(&mut report, &loaded.config));
    step!(
        "valkey",
        cluster::valkey(&mut report, loaded, options).await
    );
    step!(
        "bucket",
        cluster::bucket(&mut report, loaded, env, options).await
    );
    step!(
        "exposure",
        remote::exposure(&mut report, loaded, options, env).await
    );
    step!(
        "public-url",
        remote::public_url_check(&mut report, loaded, options).await
    );
    step!(
        "sse",
        remote::sse(&mut report, loaded, &state, options).await
    );
    step!("smtp", mail::smtp(&mut report, loaded, options).await);
    state.close().await;
    report
}

/// `doctor`: runs the checks and prints them; an error when any check failed.
///
/// # Errors
/// Some check failed, or writing failed.
pub async fn doctor(
    loaded: &Loaded,
    env: &BTreeMap<String, String>,
    options: &DoctorOptions,
    out: &mut dyn Write,
) -> Result<(), Error> {
    let report = run(loaded, env, options).await;
    if options.json {
        writeln!(out, "{}", report.to_json())?;
    } else {
        report.write_text(out)?;
    }
    if report.failed() {
        return Err(fail("doctor found problems"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_json_carry_status_detail_and_hint() {
        let mut report = Report::default();
        report.ok("config", "manthan.toml");
        report.fail(
            "database",
            "2 pending migrations",
            "run `manthan-server migrate`",
        );
        report.skip("sse", "no API key");
        let mut out = Vec::new();
        report.write_text(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("[ok  ] config: manthan.toml\n"), "{text}");
        assert!(
            text.contains(
                "[FAIL] database: 2 pending migrations (fix: run `manthan-server migrate`)"
            ),
            "{text}"
        );
        assert!(text.contains("1 ok, 0 warn, 1 fail, 1 skipped"), "{text}");
        let json = report.to_json();
        assert_eq!(json["ok"], false);
        assert_eq!(json["summary"]["fail"], 1);
        assert_eq!(json["checks"][1]["hint"], "run `manthan-server migrate`");
        assert_eq!(json["checks"][2]["status"], "skip");
        assert!(report.failed());
    }

    #[test]
    fn every_check_name_is_unique() {
        let names: BTreeSet<_> = CHECKS.iter().collect();
        assert_eq!(names.len(), CHECKS.len());
    }
}
