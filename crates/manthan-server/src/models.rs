//! `manthan-server models …`: the model catalog from the command line, through the same
//! [`Catalog`] as the admin API. Registration uses the `POST /admin/models` checks.

use std::io::Write;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_catalog::{
    Catalog, CatalogError, DownloadRequest, DownloadView, OllamaImportRequest, RegisterModel,
    Registrar,
};
use manthan_db::{Actor, DownloadRow, DownloadStatus, Outcome, PageReq, RepoError, Repos};
use manthan_gateway::admin_catalog::text;
use manthan_gateway::admin_models::{CreateModelRequest, new_model};
use manthan_protocol::ids::{DownloadId, ModelId};
use manthan_protocol::time::Clock;
use manthan_telemetry::{AuditEvent, AuditSink};
use serde_json::{Value, json};

use crate::boot::{Core, Error, fail};
use crate::cli::{ModelArgs, ModelsCommand};

#[allow(clippy::needless_pass_by_value)] // Used as `map_err(catalog_error)`.
fn catalog_error(e: CatalogError) -> Error {
    fail(format!("{}: {e}", e.code().as_str()))
}

fn event(action: &'static str, kind: &'static str, id: String, details: Value) -> AuditEvent {
    AuditEvent {
        actor: Actor::Cli,
        action,
        target_kind: kind,
        target_id: id,
        outcome: Outcome::Success,
        ip: None,
        user_agent: None,
        request_id: None,
        details,
    }
}

/// Inserts the model straight into the database (no running registry to reload).
struct CliRegistrar {
    repos: Repos,
    audit: Arc<dyn AuditSink>,
    clock: Arc<dyn Clock>,
}

#[async_trait]
impl Registrar for CliRegistrar {
    async fn register(
        &self,
        _job: &DownloadRow,
        model: RegisterModel,
    ) -> Result<uuid::Uuid, String> {
        let req: CreateModelRequest =
            serde_json::from_value(model.body.clone()).map_err(|e| format!("model body: {e}"))?;
        let mut new = new_model(req, self.clock.now()).map_err(text)?;
        new.settings.origin = Some(model.origin.clone());
        // The model and its entry are one unit (request 83).
        let mut work = self.repos.atomic.begin().await.map_err(|e| e.to_string())?;
        let row = work.create_model(new).await.map_err(|e| match e {
            RepoError::Conflict(_) => "already_exists: a model or alias has this name".to_owned(),
            other => other.to_string(),
        })?;
        let details = json!({"name": row.name, "origin": model.origin});
        let id = ModelId::from_uuid(row.id).to_string();
        let entry = event("model.create", "model", id, details);
        work.audit(self.audit.row(entry, self.clock.now()))
            .await
            .map_err(|e| e.to_string())?;
        work.commit().await.map_err(|e| e.to_string())?;
        Ok(row.id)
    }
}

fn fields(m: &ModelArgs) -> Value {
    json!({
        "name": m.name, "display_name": m.display_name, "capabilities": m.capabilities,
        "ctx_size": m.ctx_size, "parallel": m.parallel, "max_output_tokens": m.max_output_tokens,
        "accept_license": m.accept_license,
    })
}

fn line(out: &mut dyn Write, view: &DownloadView) -> std::io::Result<()> {
    let pct = (view.bytes_done * 100)
        .checked_div(view.bytes_total)
        .unwrap_or(0);
    let error = view
        .error
        .as_ref()
        .map_or(String::new(), |e| format!("  {}: {}", e.code, e.message));
    writeln!(
        out,
        "{}  {:<11} {:>3}%  {} / {} bytes  {} → {}{error}",
        view.id, view.status, pct, view.bytes_done, view.bytes_total, view.repo, view.model_name
    )
}

async fn follow(catalog: &Catalog, row: DownloadRow, out: &mut dyn Write) -> Result<(), Error> {
    let mut last = (String::new(), u64::MAX);
    let done = catalog
        .wait(row.id, |view| {
            let pct = (view.bytes_done * 10)
                .checked_div(view.bytes_total)
                .unwrap_or(0);
            if (view.status.to_owned(), pct) != last {
                last = (view.status.to_owned(), pct);
                let _ = line(out, view);
            }
        })
        .await
        .map_err(catalog_error)?;
    if done.status == DownloadStatus::Done {
        writeln!(
            out,
            "Registered model {}. Restart a running server to serve it.",
            done.model_name
        )?;
        Ok(())
    } else {
        Err(fail(format!("download {}", done.status.as_str())))
    }
}

/// Writes the audit entry of a prepared job, then runs it; without the entry the job is
/// dropped (review L9).
async fn audited_start(
    core: &Core,
    catalog: &Arc<Catalog>,
    action: &'static str,
    job: uuid::Uuid,
    id: String,
    details: Value,
) -> Result<(), Error> {
    if let Err(e) = core
        .audit
        .record(event(action, "model_download", id, details))
        .await
    {
        catalog
            .abandon(job, "The audit entry could not be written.")
            .await;
        return Err(e.into());
    }
    catalog.start(job);
    Ok(())
}

/// `models …`.
///
/// # Errors
/// The catalog errors, with their api.md codes.
#[allow(clippy::too_many_lines)] // One arm per subcommand.
pub async fn run(core: &Core, command: ModelsCommand, out: &mut dyn Write) -> Result<(), Error> {
    let registrar = Arc::new(CliRegistrar {
        repos: core.repos.clone(),
        audit: core.audit.clone(),
        clock: core.clock.clone(),
    });
    let catalog = Catalog::new(
        &core.loaded.config,
        core.flags.clone(),
        core.repos.clone(),
        registrar,
        core.clock.clone(),
    )
    .map_err(catalog_error)?;
    match command {
        ModelsCommand::Curated => {
            for m in catalog.curated().map_err(catalog_error)? {
                writeln!(
                    out,
                    "{}  {}  {}  ~{} MB  {}",
                    m.name,
                    m.repo,
                    m.file,
                    m.size_mb,
                    m.license.unwrap_or_default()
                )?;
            }
        }
        ModelsCommand::Search { query, limit } => {
            for m in catalog.search(&query, limit).await.map_err(catalog_error)? {
                let gated = if m.gated == Value::Bool(false) {
                    ""
                } else {
                    "  (gated)"
                };
                writeln!(
                    out,
                    "{}  downloads {}  likes {}  {}{gated}",
                    m.id,
                    m.downloads,
                    m.likes,
                    m.license.unwrap_or_default()
                )?;
            }
        }
        ModelsCommand::Files {
            repo,
            revision,
            ctx_size,
        } => {
            let r = catalog
                .repo_files(&repo, revision.as_deref(), ctx_size)
                .await
                .map_err(catalog_error)?;
            writeln!(
                out,
                "{} @ {}  licence {}  gated {}",
                r.repo,
                r.sha,
                r.license.unwrap_or_default(),
                r.gated
            )?;
            for v in &r.variants {
                let fits = if v.fits { "fits" } else { "over budget" };
                let incomplete = if v.complete { "" } else { "  (incomplete)" };
                writeln!(
                    out,
                    "  {}  {}  {} bytes  {} shard(s)  ~{} MB  {fits}{incomplete}",
                    v.id,
                    v.quantization.as_deref().unwrap_or("?"),
                    v.size,
                    v.shards,
                    v.memory_estimate_mb
                )?;
            }
            for p in &r.mmproj {
                writeln!(out, "  mmproj {}  {} bytes", p.path, p.size)?;
            }
        }
        ModelsCommand::Install(args) => {
            let mut body = fields(&args.model);
            body["repo"] = json!(args.repo);
            body["files"] = json!(args.files);
            body["revision"] = json!(args.revision);
            body["mmproj"] = json!(args.mmproj);
            let req: DownloadRequest = serde_json::from_value(body)?;
            let row = catalog
                .prepare_download(req, None)
                .await
                .map_err(catalog_error)?;
            let details = json!({"repo": row.repo, "sha": row.revision, "name": row.model_name, "license": row.license, "license_accepted": true});
            let id = DownloadId::from_uuid(row.id).to_string();
            audited_start(
                core,
                &catalog,
                "catalog.download.start",
                row.id,
                id,
                details,
            )
            .await?;
            follow(&catalog, row, out).await?;
        }
        ModelsCommand::Downloads { status } => {
            let status = status
                .map(|s| {
                    DownloadStatus::from_db(&s).ok_or_else(|| fail(format!("unknown status {s}")))
                })
                .transpose()?;
            let page = core
                .repos
                .downloads
                .list(
                    status,
                    PageReq {
                        limit: 100,
                        after: None,
                    },
                )
                .await?;
            for row in &page.items {
                line(out, &catalog.view(row))?;
            }
        }
        ModelsCommand::OllamaList => {
            let list = catalog.ollama_list().map_err(catalog_error)?;
            if !list.dir_found {
                writeln!(
                    out,
                    "No Ollama store found (catalog.ollama.dir, OLLAMA_MODELS, ~/.ollama/models)."
                )?;
            }
            for m in list.data {
                let ok = if m.compatible {
                    "ok".to_owned()
                } else {
                    m.note.unwrap_or_default()
                };
                writeln!(
                    out,
                    "{}:{}  {} bytes  {}  {}",
                    m.ollama_name,
                    m.tag,
                    m.size,
                    m.architecture.unwrap_or_default(),
                    ok
                )?;
            }
        }
        ModelsCommand::ImportOllama(args) => {
            let mut body = fields(&args.model);
            body["ollama_name"] = json!(args.ollama_name);
            let req: OllamaImportRequest = serde_json::from_value(body)?;
            let row = catalog
                .prepare_ollama_import(req, None)
                .await
                .map_err(catalog_error)?;
            let details = json!({"ollama": row.repo, "digest": row.revision, "name": row.model_name, "license": row.license, "license_accepted": true});
            let id = DownloadId::from_uuid(row.id).to_string();
            audited_start(core, &catalog, "catalog.ollama.import", row.id, id, details).await?;
            follow(&catalog, row, out).await?;
        }
    }
    Ok(())
}
