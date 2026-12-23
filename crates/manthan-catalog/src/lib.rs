//! The model catalog (1.K, api.md § Model catalog): search Hugging Face for GGUF models, download
//! one with checksum checks and resume, and import models from the local Ollama store. Finished
//! jobs are registered through a [`Registrar`], which runs the `POST /admin/models` validation.
//! Shared by the gateway routes and the `manthan-server models` CLI.

mod curated;
mod disk;
mod error;
pub mod gguf;
pub mod hf;
mod jobs;
pub mod names;
pub mod ollama;
pub mod variants;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manthan_config::Config;
use manthan_db::{DownloadFile, DownloadRow, DownloadSource, DownloadStatus, NewDownload, Repos};
use manthan_flags::{EvalContext, Flags, FlagsExt as _};
use manthan_protocol::ids::{DownloadId, ModelId, UserId};
use manthan_protocol::time::Clock;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub use curated::CuratedModel;
pub use error::CatalogError;
pub use hf::{CatalogModel, HfClient};
pub use ollama::OllamaModel;
pub use variants::{Projector, Variant};

/// The flag of the Hugging Face routes.
pub const FLAG_CATALOG: &str = "models.catalog.enabled";
/// The flag of the Ollama routes.
pub const FLAG_OLLAMA: &str = "models.ollama.import_enabled";

const CAPABILITIES: [&str; 6] = [
    "chat",
    "completions",
    "embeddings",
    "tools",
    "json_schema",
    "vision",
];
const DEFAULT_CTX: u32 = 8192;
const MIB: u64 = 1 << 20;

/// What a finished job asks the registry for.
#[derive(Clone, Debug, PartialEq)]
pub struct RegisterModel {
    /// A `POST /admin/models` body.
    pub body: Value,
    /// `settings.origin`.
    pub origin: Value,
    /// Load once registered.
    pub load: bool,
}

/// Registers a finished job's files as a model with the `POST /admin/models` validation.
#[async_trait]
pub trait Registrar: Send + Sync + 'static {
    /// The new model's id, or why it was refused.
    async fn register(&self, job: &DownloadRow, model: RegisterModel) -> Result<Uuid, String>;
}

/// Free bytes under a directory.
pub type FreeSpace = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// Test seams; the defaults are the real behaviour.
#[derive(Clone, Default)]
pub struct CatalogOptions {
    /// Also allow `http` to loopback hosts (mock servers).
    pub loopback_http: bool,
    /// Replaces the statvfs probe.
    pub free_space: Option<FreeSpace>,
}

/// The catalog service. Cheap to share as `Arc<Catalog>`.
pub struct Catalog {
    hf: HfClient,
    flags: Arc<dyn Flags>,
    repos: Repos,
    registrar: Arc<dyn Registrar>,
    clock: Arc<dyn Clock>,
    models_dir: PathBuf,
    ollama_dir: Option<PathBuf>,
    curated_file: PathBuf,
    slots: Arc<Semaphore>,
    jobs: Mutex<HashMap<Uuid, CancellationToken>>,
    progress: Mutex<HashMap<Uuid, u64>>,
    free_space: FreeSpace,
    /// `catalog.ollama.hard_link` (review M4: copying is the default).
    hard_link: bool,
    /// This process's runner id (review M3): one per `Catalog`, so per server or CLI process.
    runner: String,
    /// `catalog.job_lease`.
    lease: std::time::Duration,
}

/// Body of `POST /admin/catalog/downloads`.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadRequest {
    pub repo: String,
    #[serde(default)]
    pub revision: Option<String>,
    pub files: Vec<String>,
    #[serde(default)]
    pub mmproj: Option<String>,
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    #[serde(default)]
    pub ctx_size: Option<u32>,
    #[serde(default)]
    pub parallel: Option<u32>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub accept_license: Option<bool>,
    #[serde(default)]
    pub load: bool,
}

/// Body of `POST /admin/catalog/ollama/import`.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OllamaImportRequest {
    pub ollama_name: String,
    #[serde(default)]
    pub tag: Option<String>,
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    #[serde(default)]
    pub ctx_size: Option<u32>,
    #[serde(default)]
    pub parallel: Option<u32>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub accept_license: Option<bool>,
    #[serde(default)]
    pub load: bool,
}

/// `GET /admin/catalog/repos/{owner}/{repo}/files`.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CatalogRepo {
    pub object: &'static str,
    pub repo: String,
    pub revision: String,
    pub sha: String,
    pub gated: Value,
    pub license: Option<String>,
    pub license_name: Option<String>,
    pub license_link: Option<String>,
    pub memory_budget_mb: u32,
    pub ctx_size: u32,
    pub variants: Vec<Variant>,
    pub mmproj: Vec<Projector>,
    pub other_files: usize,
}

/// `GET /admin/catalog/ollama`.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OllamaListing {
    pub object: &'static str,
    pub dir_found: bool,
    pub data: Vec<OllamaModel>,
}

/// A job error in the Download object.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct JobError {
    pub code: String,
    pub message: String,
}

/// The Download object (api.md § Model catalog).
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DownloadView {
    pub id: String,
    pub object: &'static str,
    pub source: &'static str,
    pub repo: String,
    pub revision: String,
    pub files: Vec<DownloadFile>,
    pub model_name: String,
    pub status: &'static str,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub error: Option<JobError>,
    pub license: Option<String>,
    pub license_accepted: bool,
    pub load: bool,
    pub model_id: Option<String>,
    pub created_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Registration fields shared by both job kinds.
struct Fields<'a> {
    name: &'a str,
    display_name: Option<&'a String>,
    capabilities: Option<&'a Vec<String>>,
    ctx_size: Option<u32>,
    parallel: Option<u32>,
    max_output_tokens: Option<u32>,
    accept_license: Option<bool>,
    load: bool,
}

impl Fields<'_> {
    /// The early checks; the registrar runs the full `POST /admin/models` validation again.
    fn check(&self) -> Result<Value, CatalogError> {
        if self.accept_license != Some(true) {
            return Err(CatalogError::LicenseNotAccepted);
        }
        if !names::valid_model_name(self.name) {
            return Err(CatalogError::invalid(
                "name",
                "Model names are lowercase letters, digits, '-', '_' and '.' (catalog and ollama are reserved).",
            ));
        }
        if let Some(caps) = self.capabilities
            && (caps.is_empty() || caps.iter().any(|c| !CAPABILITIES.contains(&c.as_str())))
        {
            return Err(CatalogError::invalid("capabilities", "Unknown capability."));
        }
        let ctx = self.ctx_size.unwrap_or(DEFAULT_CTX);
        let out = self.max_output_tokens.unwrap_or(4096.min(ctx));
        if !(256..=1_048_576).contains(&ctx) || out == 0 || out > ctx {
            return Err(CatalogError::invalid(
                "max_output_tokens",
                "Needs 0 < max_output_tokens ≤ ctx_size.",
            ));
        }
        if let Some(d) = self.display_name
            && (d.chars().count() > 100 || d.chars().any(char::is_control))
        {
            return Err(CatalogError::invalid(
                "display_name",
                "At most 100 characters, no control characters.",
            ));
        }
        Ok(json!({
            "display_name": self.display_name,
            "capabilities": self.capabilities,
            "ctx_size": ctx,
            "parallel": self.parallel.unwrap_or(1).clamp(1, 64),
            "max_output_tokens": out,
            "load": self.load,
        }))
    }
}

impl Catalog {
    /// The real service.
    pub fn new(
        config: &Config,
        flags: Arc<dyn Flags>,
        repos: Repos,
        registrar: Arc<dyn Registrar>,
        clock: Arc<dyn Clock>,
    ) -> Result<Arc<Self>, CatalogError> {
        Self::build(
            config,
            flags,
            repos,
            registrar,
            clock,
            CatalogOptions::default(),
        )
    }

    /// With test seams (feature `test-util`).
    #[cfg(feature = "test-util")]
    pub fn with_options(
        config: &Config,
        flags: Arc<dyn Flags>,
        repos: Repos,
        registrar: Arc<dyn Registrar>,
        clock: Arc<dyn Clock>,
        options: CatalogOptions,
    ) -> Result<Arc<Self>, CatalogError> {
        Self::build(config, flags, repos, registrar, clock, options)
    }

    fn build(
        config: &Config,
        flags: Arc<dyn Flags>,
        repos: Repos,
        registrar: Arc<dyn Registrar>,
        clock: Arc<dyn Clock>,
        options: CatalogOptions,
    ) -> Result<Arc<Self>, CatalogError> {
        let cat = &config.catalog;
        Ok(Arc::new(Self {
            hf: HfClient::new(cat, options.loopback_http)?,
            flags,
            repos,
            registrar,
            clock,
            models_dir: config.backends.models_dir.clone(),
            ollama_dir: ollama::store_dir(&cat.ollama.dir),
            curated_file: cat.curated_file.clone(),
            slots: Arc::new(Semaphore::new(
                cat.max_concurrent_downloads.clamp(1, 4) as usize
            )),
            jobs: Mutex::default(),
            progress: Mutex::default(),
            free_space: options
                .free_space
                .unwrap_or_else(|| Arc::new(disk::free_bytes)),
            hard_link: cat.ollama.hard_link,
            runner: Uuid::now_v7().to_string(),
            lease: cat.job_lease,
        }))
    }

    fn gate(&self, flag: &'static str) -> Result<(), CatalogError> {
        let ctx = EvalContext::default();
        let on = match flag {
            FLAG_CATALOG => self.flags.models_catalog_enabled(&ctx),
            _ => self.flags.models_ollama_import_enabled(&ctx),
        };
        if on {
            Ok(())
        } else {
            Err(CatalogError::Disabled(flag))
        }
    }

    /// `GET /admin/catalog/curated`.
    pub fn curated(&self) -> Result<Vec<CuratedModel>, CatalogError> {
        self.gate(FLAG_CATALOG)?;
        curated::load(&self.curated_file)
    }

    /// `GET /admin/catalog/search`.
    pub async fn search(
        &self,
        q: &str,
        limit: Option<u32>,
    ) -> Result<Vec<CatalogModel>, CatalogError> {
        self.gate(FLAG_CATALOG)?;
        let q = q.trim();
        if q.is_empty() || q.chars().count() > 100 || q.chars().any(char::is_control) {
            return Err(CatalogError::invalid("q", "1 to 100 characters."));
        }
        let limit = limit.unwrap_or(20);
        if !(1..=50).contains(&limit) {
            return Err(CatalogError::invalid("limit", "1 to 50."));
        }
        self.hf.search(q, limit).await
    }

    /// `GET /admin/catalog/repos/{owner}/{repo}/files`.
    pub async fn repo_files(
        &self,
        repo: &str,
        revision: Option<&str>,
        ctx_size: Option<u32>,
    ) -> Result<CatalogRepo, CatalogError> {
        self.gate(FLAG_CATALOG)?;
        let revision = check_repo(repo, revision)?;
        let ctx_size = ctx_size.unwrap_or(DEFAULT_CTX);
        if !(256..=1_048_576).contains(&ctx_size) {
            return Err(CatalogError::invalid("ctx_size", "256 to 1048576."));
        }
        let info = self.hf.info(repo, &revision).await?;
        let (files, other_files) = self.hf.tree(repo, &info.sha).await?;
        let budget = self.flags.models_memory_budget_mb(&EvalContext::default());
        let (variants, mmproj) = variants::group(&files, ctx_size, budget);
        Ok(CatalogRepo {
            object: "catalog_repo",
            repo: repo.to_owned(),
            revision,
            sha: info.sha,
            gated: info.gated,
            license: info.license,
            license_name: info.license_name,
            license_link: info.license_link,
            memory_budget_mb: budget,
            ctx_size,
            variants,
            mmproj,
            other_files,
        })
    }

    async fn name_is_free(&self, name: &str) -> Result<(), CatalogError> {
        let taken = self
            .repos
            .models
            .list(false)
            .await?
            .iter()
            .any(|m| m.name == name)
            || self
                .repos
                .models
                .list_aliases()
                .await?
                .iter()
                .any(|a| a.alias == name)
            || self
                .repos
                .downloads
                .unfinished()
                .await?
                .iter()
                .any(|d| d.model_name == name);
        if taken {
            return Err(CatalogError::AlreadyExists(format!(
                "a model, alias or running download is already called {name}"
            )));
        }
        Ok(())
    }

    /// Ollama blobs will be hard-linked: the option is on and the store shares a filesystem
    /// with `models_dir`.
    pub(crate) fn links_ollama(&self) -> bool {
        self.hard_link
            && self.ollama_dir.as_ref().is_some_and(|d| {
                disk::same_filesystem(&d.join("blobs"), &disk::nearest_existing(&self.models_dir))
            })
    }

    /// Size limit and free disk for `to_write` bytes, plus the bytes other live jobs still
    /// have to write (review L5), plus the margin flag. `this` is the job asking, if any.
    async fn check_space(
        &self,
        total: u64,
        to_write: u64,
        this: Option<Uuid>,
    ) -> Result<(), CatalogError> {
        let ctx = EvalContext::default();
        let max = self.flags.models_catalog_max_download_bytes(&ctx);
        if total > max {
            return Err(CatalogError::TooLarge { bytes: total, max });
        }
        let margin = u64::from(self.flags.models_catalog_min_free_disk_mb(&ctx)) * MIB;
        let reserved: u64 = self
            .repos
            .downloads
            .unfinished()
            .await?
            .iter()
            .filter(|d| Some(d.id) != this)
            .map(|d| d.bytes_total.saturating_sub(d.bytes_done))
            .fold(0, u64::saturating_add);
        let probe = disk::nearest_existing(&self.models_dir);
        let Some(free) = (self.free_space)(&probe) else {
            tracing::warn!(
                dir = %probe.display(),
                "free disk space is unknown on this platform; models.catalog.min_free_disk_mb is not enforced"
            );
            return Ok(());
        };
        let needed = to_write.saturating_add(reserved).saturating_add(margin);
        if free < needed {
            return Err(CatalogError::InsufficientStorage {
                needed_mb: needed.div_ceil(MIB),
                free_mb: free / MIB,
            });
        }
        Ok(())
    }

    /// `POST /admin/catalog/downloads`: [`Self::prepare_download`], then [`Self::start`].
    pub async fn start_download(
        self: &Arc<Self>,
        req: DownloadRequest,
        by: Option<Uuid>,
    ) -> Result<DownloadRow, CatalogError> {
        let row = self.prepare_download(req, by).await?;
        self.start(row.id);
        Ok(row)
    }

    /// Checks, pins the revision and creates the job as `queued`, without running it: the
    /// caller writes its audit entry first, then calls [`Self::start`] (review L9).
    #[allow(clippy::too_many_lines)] // One linear sequence of checks.
    pub async fn prepare_download(
        self: &Arc<Self>,
        req: DownloadRequest,
        by: Option<Uuid>,
    ) -> Result<DownloadRow, CatalogError> {
        self.gate(FLAG_CATALOG)?;
        let fields = Fields {
            name: &req.name,
            display_name: req.display_name.as_ref(),
            capabilities: req.capabilities.as_ref(),
            ctx_size: req.ctx_size,
            parallel: req.parallel,
            max_output_tokens: req.max_output_tokens,
            accept_license: req.accept_license,
            load: req.load,
        };
        let request = fields.check()?;
        let revision = check_repo(&req.repo, req.revision.as_deref())?;
        if req.files.is_empty()
            || req.files.len() > 64
            || !req.files.iter().all(|f| names::valid_file(f))
        {
            return Err(CatalogError::invalid(
                "files",
                "One to 64 .gguf paths of the repo.",
            ));
        }
        if req
            .mmproj
            .as_ref()
            .is_some_and(|m| !names::valid_file(m) || !variants::is_mmproj(m))
        {
            return Err(CatalogError::invalid(
                "mmproj",
                "A projector (mmproj) .gguf file of the repo.",
            ));
        }
        self.name_is_free(&req.name).await?;
        let info = self.hf.info(&req.repo, &revision).await?;
        let (files, _) = self.hf.tree(&req.repo, &info.sha).await?;
        let (variants, projectors) = variants::group(&files, DEFAULT_CTX, u32::MAX);
        let mut wanted = req.files.clone();
        wanted.sort();
        let variant = variants
            .iter()
            .find(|v| {
                let mut have = v.files.clone();
                have.sort();
                have == wanted
            })
            .ok_or_else(|| CatalogError::invalid("files", "The files must be exactly one variant of the repo (all shards of a split model)."))?;
        if !variant.complete {
            return Err(CatalogError::invalid(
                "files",
                "This split model is missing shards in the repo.",
            ));
        }
        let mut list: Vec<DownloadFile> = variant
            .files
            .iter()
            .zip(&variant.sha256)
            .map(|(path, sha)| DownloadFile {
                path: path.clone(),
                size: files.iter().find(|f| &f.path == path).map_or(0, |f| f.size),
                sha256: sha.clone(),
                target: names::hf_target(&req.repo, path),
                kind: "model".to_owned(),
            })
            .collect();
        if let Some(m) = &req.mmproj {
            let p = projectors
                .iter()
                .find(|p| &p.path == m)
                .ok_or_else(|| CatalogError::invalid("mmproj", "Not a projector of this repo."))?;
            list.push(DownloadFile {
                path: p.path.clone(),
                size: p.size,
                sha256: p.sha256.clone(),
                target: names::hf_target(&req.repo, &p.path),
                kind: "mmproj".to_owned(),
            });
        }
        for f in &list {
            manthan_backends::check_model_path(&f.target)
                .map_err(|_| CatalogError::invalid("files", "The target path is not allowed."))?;
        }
        let total: u64 = list.iter().map(|f| f.size).sum();
        self.check_space(total, total, None).await?;
        let new = NewDownload {
            id: Uuid::now_v7(),
            source: DownloadSource::HuggingFace,
            repo: req.repo.clone(),
            revision: info.sha,
            files: list,
            model_name: req.name.clone(),
            request,
            bytes_total: total,
            license: info.license,
            created_by: by,
            created_at: self.clock.now(),
        };
        Ok(self.repos.downloads.create(new).await?)
    }

    /// `GET /admin/catalog/ollama`.
    pub fn ollama_list(&self) -> Result<OllamaListing, CatalogError> {
        self.gate(FLAG_OLLAMA)?;
        let found = self.ollama_dir.as_deref().and_then(ollama::list);
        Ok(OllamaListing {
            object: "list",
            dir_found: found.is_some(),
            data: found.unwrap_or_default(),
        })
    }

    /// `POST /admin/catalog/ollama/import`: [`Self::prepare_ollama_import`], then [`Self::start`].
    pub async fn start_ollama_import(
        self: &Arc<Self>,
        req: OllamaImportRequest,
        by: Option<Uuid>,
    ) -> Result<DownloadRow, CatalogError> {
        let row = self.prepare_ollama_import(req, by).await?;
        self.start(row.id);
        Ok(row)
    }

    /// As [`Self::prepare_download`], for an Ollama import.
    pub async fn prepare_ollama_import(
        self: &Arc<Self>,
        req: OllamaImportRequest,
        by: Option<Uuid>,
    ) -> Result<DownloadRow, CatalogError> {
        self.gate(FLAG_OLLAMA)?;
        let fields = Fields {
            name: &req.name,
            display_name: req.display_name.as_ref(),
            capabilities: req.capabilities.as_ref(),
            ctx_size: req.ctx_size,
            parallel: req.parallel,
            max_output_tokens: req.max_output_tokens,
            accept_license: req.accept_license,
            load: req.load,
        };
        let request = fields.check()?;
        let (ns, name, tag) = ollama::parse_name(&req.ollama_name, req.tag.as_deref())?;
        let dir = self.ollama_dir.clone().ok_or(CatalogError::NotFound)?;
        let found = ollama::read_model(&dir, &ns, &name, &tag)?;
        let (true, Some(layer)) = (found.compatible, found.model_layer.clone()) else {
            return Err(CatalogError::Incompatible(
                found.note.unwrap_or_else(|| "not a GGUF model".to_owned()),
            ));
        };
        self.name_is_free(&req.name).await?;
        // One directory per name part: segments cannot hold '/' and never start with '.', so
        // two names never map to one path (review L7: `foo-bar:baz` vs `foo:bar-baz`).
        let base = format!("ollama/{ns}/{name}/{tag}");
        let mut list = vec![DownloadFile {
            path: format!("sha256-{}", layer.digest),
            size: layer.size,
            sha256: layer.digest.clone(),
            target: format!("{base}/model.gguf"),
            kind: "model".to_owned(),
        }];
        if let Some(p) = &found.projector {
            list.push(DownloadFile {
                path: format!("sha256-{}", p.digest),
                size: p.size,
                sha256: p.digest.clone(),
                target: format!("{base}/mmproj.gguf"),
                kind: "mmproj".to_owned(),
            });
        }
        for f in &list {
            manthan_backends::check_model_path(&f.target).map_err(|_| {
                CatalogError::invalid("ollama_name", "The target path is not allowed.")
            })?;
        }
        let total: u64 = list.iter().map(|f| f.size).sum();
        // A hard link (when enabled) needs no space; a copy needs all of it.
        let to_write = if self.links_ollama() { 0 } else { total };
        self.check_space(total, to_write, None).await?;
        let license = found.license.as_ref().and_then(|t| {
            t.lines()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().chars().take(100).collect())
        });
        let new = NewDownload {
            id: Uuid::now_v7(),
            source: DownloadSource::Ollama,
            repo: format!("{}:{tag}", found.ollama_name),
            revision: format!("sha256:{}", layer.digest),
            files: list,
            model_name: req.name.clone(),
            request,
            bytes_total: total,
            license,
            created_by: by,
            created_at: self.clock.now(),
        };
        Ok(self.repos.downloads.create(new).await?)
    }

    /// Runs a prepared job.
    pub fn start(self: &Arc<Self>, id: Uuid) {
        self.spawn(id);
    }

    /// Drops a prepared job that must not run (its audit entry could not be written).
    pub async fn abandon(&self, id: Uuid, why: &str) {
        let error = ("io_error".to_owned(), why.to_owned());
        if let Err(e) = self
            .repos
            .downloads
            .cancel(id, error, self.clock.now())
            .await
        {
            tracing::error!(download = %id, error = %e, "could not drop a prepared catalog job");
        }
    }

    /// `GET /admin/catalog/downloads/{id}`.
    pub async fn get(&self, id: Uuid) -> Result<DownloadRow, CatalogError> {
        Ok(self.repos.downloads.get(id).await?)
    }

    /// `DELETE /admin/catalog/downloads/{id}`.
    pub async fn cancel(&self, id: Uuid) -> Result<DownloadRow, CatalogError> {
        // One conditional update decides: a job that reached `registering` is not cancelled,
        // so a model is never registered for a job that reads `cancelled` (review M2).
        let why = ("cancelled".to_owned(), "Cancelled by an admin.".to_owned());
        let row = self
            .repos
            .downloads
            .cancel(id, why, self.clock.now())
            .await
            .map_err(|e| match e {
                manthan_db::RepoError::Conflict("registering") => CatalogError::Registering,
                manthan_db::RepoError::Conflict(_) => CatalogError::Finished,
                other => other.into(),
            })?;
        if let Some(token) = lock(&self.jobs).get(&id) {
            token.cancel();
        }
        self.remove_partial(id).await;
        Ok(row)
    }

    /// At start: resume interrupted jobs whose flag is on, fail the others.
    pub async fn recover(self: &Arc<Self>) -> Result<usize, CatalogError> {
        let mut resumed = 0;
        for row in self.repos.downloads.unfinished().await? {
            // A live lease means another process (a `models` CLI, or a second server) is
            // running the job: leave it alone (review M3).
            let now = self.clock.now();
            if row.runner_id.as_deref().is_some_and(|r| r != self.runner)
                && row.lease_until.is_some_and(|l| l >= now)
            {
                continue;
            }
            let flag = match row.source {
                DownloadSource::HuggingFace => FLAG_CATALOG,
                DownloadSource::Ollama => FLAG_OLLAMA,
            };
            let now = self.clock.now();
            if self.gate(flag).is_ok() {
                if row.status != DownloadStatus::Queued {
                    self.repos
                        .downloads
                        .set_status(row.id, DownloadStatus::Queued, None, None, now)
                        .await?;
                }
                self.spawn(row.id);
                resumed += 1;
            } else {
                let err = Some((
                    "interrupted".to_owned(),
                    format!("The server restarted while {flag} was off; start the download again."),
                ));
                self.repos
                    .downloads
                    .set_status(row.id, DownloadStatus::Failed, err, None, now)
                    .await?;
                self.remove_partial(row.id).await;
            }
        }
        Ok(resumed)
    }

    /// Waits until the job is finished (CLI).
    pub async fn wait(
        &self,
        id: Uuid,
        mut tick: impl FnMut(&DownloadView),
    ) -> Result<DownloadRow, CatalogError> {
        loop {
            let row = self.repos.downloads.get(id).await?;
            tick(&self.view(&row));
            if row.status.is_finished() {
                return Ok(row);
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }

    /// The API object, with live progress.
    pub fn view(&self, row: &DownloadRow) -> DownloadView {
        let live = lock(&self.progress).get(&row.id).copied().unwrap_or(0);
        let done = if row.status == DownloadStatus::Done {
            row.bytes_total
        } else {
            row.bytes_done.max(live)
        };
        DownloadView {
            id: DownloadId::from_uuid(row.id).to_string(),
            object: "model_download",
            source: row.source.as_str(),
            repo: row.repo.clone(),
            revision: row.revision.clone(),
            files: row.files.clone(),
            model_name: row.model_name.clone(),
            status: row.status.as_str(),
            bytes_total: row.bytes_total,
            bytes_done: done.min(row.bytes_total),
            error: row.error_code.clone().map(|code| JobError {
                code,
                message: row.error_message.clone().unwrap_or_default(),
            }),
            license: row.license.clone(),
            license_accepted: row.license_accepted,
            load: row.request["load"].as_bool().unwrap_or(false),
            model_id: row.model_id.map(|m| ModelId::from_uuid(m).to_string()),
            created_by: row.created_by.map(|u| UserId::from_uuid(u).to_string()),
            created_at: row.created_at.as_secs(),
            updated_at: row.updated_at.as_secs(),
            finished_at: row
                .finished_at
                .map(manthan_protocol::time::UnixMillis::as_secs),
        }
    }

    fn partial_dir(&self, id: Uuid) -> PathBuf {
        self.models_dir.join(".partial").join(id.to_string())
    }

    async fn remove_partial(&self, id: Uuid) {
        let dir = self.partial_dir(id);
        if tokio::fs::symlink_metadata(&dir)
            .await
            .is_ok_and(|m| m.is_dir())
        {
            let _ = tokio::fs::remove_dir_all(&dir).await;
        }
    }
}

fn check_repo(repo: &str, revision: Option<&str>) -> Result<String, CatalogError> {
    if !names::valid_repo(repo) {
        return Err(CatalogError::invalid(
            "repo",
            "A repo is owner/name: letters, digits, '.', '_' and '-'.",
        ));
    }
    let revision = revision.unwrap_or("main");
    if !names::valid_revision(revision) {
        return Err(CatalogError::invalid(
            "revision",
            "A branch, tag or commit.",
        ));
    }
    Ok(revision.to_owned())
}
