//! [`FsPluginStore`]: marketplaces and installed plugins under the Manthan home.
//!
//! ```text
//! ~/.manthan/plugins/
//!   known_marketplaces.json          {"<name>": {"source": {...}}}
//!   installed.json                   {"<plugin>@<marketplace>": {...}}
//!   .marketplaces/<name>/            git clone or downloaded index (directories are read in place)
//!   <marketplace>/<plugin>/<version>/   installed plugin
//!   .staging/                        downloads being checked
//! ```
//!
//! Git sources are fetched with the `git` program. A plugin is checked before it is placed:
//! its manifest name must match the entry, the entry's `sha256` (when set) must match its tree
//! digest, and with `plugins.require_signature` its `plugin.sig` must verify against a trusted
//! key. Enabling writes `enabledPlugins` in the user settings file, keeping its other keys.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use manthan_settings::MarketplaceSource;
use serde::{Deserialize, Serialize};

use super::load::{MARKETPLACE_FILE, valid_name};
use super::{
    InstalledPlugin, MarketplaceEntry, MarketplaceIndex, PluginManifest, PluginSource, PluginStore,
    sign,
};
use crate::{ExtensionError, PluginDir, PluginsConfig};

/// Longest a `git` command may take.
const GIT_TIMEOUT: Duration = Duration::from_secs(300);

/// Largest `marketplace.json` downloaded.
const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;

/// A marketplace the store knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownMarketplace {
    /// Where it is.
    pub source: MarketplaceSource,
}

/// One installed plugin's record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallRecord {
    /// Installed version (folder name).
    pub version: String,
    /// Install folder.
    pub root: PathBuf,
    /// SHA-256 of the tree digest at install time.
    pub sha256: String,
    /// Signed by a trusted key at install time.
    pub verified: bool,
}

/// Which marketplaces may be used: `agent.plugins.allowed_marketplaces` (names, URLs or paths;
/// empty: any).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarketplacePolicy {
    /// Allowed names or sources; empty allows every marketplace.
    pub allowed: Vec<String>,
}

impl MarketplacePolicy {
    fn check(&self, name: &str, source: &MarketplaceSource) -> Result<(), ExtensionError> {
        if self.allowed.is_empty() {
            return Ok(());
        }
        let where_ = source_text(source);
        if self.allowed.iter().any(|a| a == name || *a == where_) {
            return Ok(());
        }
        Err(ExtensionError::Invalid {
            path: PathBuf::from(where_),
            message: format!(
                "marketplace {name} is not allowed by your organization (agent.plugins.allowed_marketplaces)"
            ),
        })
    }
}

/// A source as one line (`/plugin marketplace list`).
#[must_use]
pub fn source_text(source: &MarketplaceSource) -> String {
    match source {
        MarketplaceSource::Git { url, git_ref } => match git_ref {
            Some(r) => format!("{url}#{r}"),
            None => url.clone(),
        },
        MarketplaceSource::Url { url } => url.clone(),
        MarketplaceSource::Directory { path } => path.display().to_string(),
        _ => "(unknown source)".to_owned(),
    }
}

/// Plugins and marketplaces on disk.
#[derive(Debug, Clone)]
pub struct FsPluginStore {
    /// `~/.manthan/plugins`.
    dir: PathBuf,
    /// `~/.manthan/settings.json`.
    user_settings: PathBuf,
    config: PluginsConfig,
    policy: MarketplacePolicy,
    /// Marketplaces from settings (`extraKnownMarketplaces`).
    extra: BTreeMap<String, MarketplaceSource>,
    git: PathBuf,
    http: Option<reqwest::Client>,
}

fn invalid(path: &Path, message: impl Into<String>) -> ExtensionError {
    ExtensionError::Invalid {
        path: path.to_owned(),
        message: message.into(),
    }
}

impl FsPluginStore {
    /// A store under `manthan_home` (`~/.manthan`).
    #[must_use]
    pub fn new(manthan_home: &Path, config: PluginsConfig) -> Self {
        Self {
            dir: manthan_home.join("plugins"),
            user_settings: manthan_home.join("settings.json"),
            config,
            policy: MarketplacePolicy::default(),
            extra: BTreeMap::new(),
            git: PathBuf::from("git"),
            http: crate::net::client(Duration::from_secs(10)).ok(),
        }
    }

    /// Limits marketplaces.
    #[must_use]
    pub fn with_policy(mut self, policy: MarketplacePolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Adds marketplaces from settings (`extraKnownMarketplaces`).
    #[must_use]
    pub fn with_extra_marketplaces(mut self, extra: BTreeMap<String, MarketplaceSource>) -> Self {
        self.extra = extra;
        self
    }

    /// Uses this `git` program.
    #[must_use]
    pub fn with_git(mut self, git: PathBuf) -> Self {
        self.git = git;
        self
    }

    /// Uses this HTTP client for URL marketplaces (tests).
    #[must_use]
    pub fn with_http_client(mut self, client: reqwest::Client) -> Self {
        self.http = Some(client);
        self
    }

    /// `~/.manthan/plugins`.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn known_path(&self) -> PathBuf {
        self.dir.join("known_marketplaces.json")
    }

    fn installed_path(&self) -> PathBuf {
        self.dir.join("installed.json")
    }

    fn cache_dir(&self, name: &str) -> PathBuf {
        self.dir.join(".marketplaces").join(name)
    }

    fn staging(&self) -> Result<PathBuf, ExtensionError> {
        let path = self
            .dir
            .join(".staging")
            .join(format!("{}-{}", std::process::id(), unique()));
        std::fs::create_dir_all(&path).map_err(|e| crate::io_error(&path, &e))?;
        Ok(path)
    }

    /// Known marketplaces: those added, then those from settings.
    pub fn known(&self) -> Result<BTreeMap<String, KnownMarketplace>, ExtensionError> {
        let mut known: BTreeMap<String, KnownMarketplace> =
            read_json_or_default(&self.known_path())?;
        for (name, source) in &self.extra {
            known
                .entry(name.clone())
                .or_insert_with(|| KnownMarketplace {
                    source: source.clone(),
                });
        }
        Ok(known)
    }

    fn records(&self) -> Result<BTreeMap<String, InstallRecord>, ExtensionError> {
        read_json_or_default(&self.installed_path())
    }

    fn save_records(
        &self,
        records: &BTreeMap<String, InstallRecord>,
    ) -> Result<(), ExtensionError> {
        write_json(&self.installed_path(), records)
    }

    /// The install record of `id`.
    pub fn record(&self, id: &str) -> Result<Option<InstallRecord>, ExtensionError> {
        Ok(self.records()?.remove(id))
    }

    /// The folder where a marketplace's relative plugin paths start (`None` for URL ones).
    fn marketplace_root(&self, name: &str, source: &MarketplaceSource) -> Option<PathBuf> {
        match source {
            MarketplaceSource::Git { .. } => Some(self.cache_dir(name)),
            MarketplaceSource::Directory { path } => Some(path.clone()),
            _ => None,
        }
    }

    /// Fetches the index of `source` into the cache of `name` (git clone, download) and reads it.
    async fn fetch_index(
        &self,
        name: &str,
        source: &MarketplaceSource,
    ) -> Result<MarketplaceIndex, ExtensionError> {
        match source {
            MarketplaceSource::Directory { path } => {
                if !path.is_absolute() {
                    return Err(invalid(
                        path,
                        "a directory marketplace needs an absolute path",
                    ));
                }
                read_index(&path.join(MARKETPLACE_FILE))
            }
            MarketplaceSource::Git { url, git_ref } => {
                let staging = self.staging()?;
                let checkout = staging.join("repo");
                let fetched = self.clone_repo(url, git_ref.as_deref(), &checkout).await;
                let result = fetched.and_then(|()| read_index(&checkout.join(MARKETPLACE_FILE)));
                let result = result.and_then(|index| {
                    let cache = self.cache_dir(name);
                    replace_dir(&checkout, &cache)?;
                    Ok(index)
                });
                let _ = std::fs::remove_dir_all(&staging);
                result
            }
            MarketplaceSource::Url { url } => {
                let text = self.download(url).await?;
                let index = parse_index(&text, Path::new(url))?;
                let cache = self.cache_dir(name).join(MARKETPLACE_FILE);
                if let Some(parent) = cache.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| crate::io_error(parent, &e))?;
                }
                std::fs::write(&cache, &text).map_err(|e| crate::io_error(&cache, &e))?;
                Ok(index)
            }
            _ => Err(invalid(
                Path::new(name),
                "this marketplace source is not supported",
            )),
        }
    }

    /// The cached index of a known marketplace (fetching it when there is no cache yet).
    async fn index(
        &self,
        name: &str,
    ) -> Result<(MarketplaceIndex, MarketplaceSource), ExtensionError> {
        let known = self.known()?;
        let Some(m) = known.get(name) else {
            return Err(invalid(
                Path::new(name),
                format!(
                    "no marketplace named {name}; add it with `manthan plugin marketplace add`"
                ),
            ));
        };
        self.policy.check(name, &m.source)?;
        let cached = match &m.source {
            MarketplaceSource::Directory { path } => Some(path.join(MARKETPLACE_FILE)),
            _ => Some(self.cache_dir(name).join(MARKETPLACE_FILE)),
        };
        let index = match cached.filter(|p| p.is_file()) {
            Some(path) => read_index(&path)?,
            None => self.fetch_index(name, &m.source).await?,
        };
        Ok((index, m.source.clone()))
    }

    async fn download(&self, url: &str) -> Result<String, ExtensionError> {
        let checked = crate::net::check_url(url).map_err(|e| invalid(Path::new(url), e))?;
        let client = self
            .http
            .as_ref()
            .ok_or_else(|| invalid(Path::new(url), "no HTTP client"))?;
        let response = client
            .get(checked)
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| invalid(Path::new(url), format!("download failed: {e}")))?;
        if !response.status().is_success() {
            return Err(invalid(
                Path::new(url),
                format!("download failed: {}", response.status()),
            ));
        }
        let body = crate::net::read_capped(response, MAX_INDEX_BYTES)
            .await
            .map_err(|e| invalid(Path::new(url), e))?;
        String::from_utf8(body).map_err(|_| invalid(Path::new(url), "the index is not UTF-8"))
    }

    async fn git(&self, args: &[&str], cwd: Option<&Path>) -> Result<(), ExtensionError> {
        let mut cmd = tokio::process::Command::new(&self.git);
        // Files come out byte for byte as committed: the signature covers those bytes, and
        // Git for Windows turns line endings into CRLF by default.
        cmd.args([
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        let what = format!("git {}", args.join(" "));
        let output = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
            .await
            .map_err(|_| invalid(Path::new("git"), format!("{what} took too long")))?
            .map_err(|e| {
                invalid(
                    Path::new("git"),
                    format!("cannot run {}: {e}", self.git.display()),
                )
            })?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(invalid(
            Path::new("git"),
            format!("{what} failed: {}", stderr.trim()),
        ))
    }

    async fn clone_repo(
        &self,
        url: &str,
        git_ref: Option<&str>,
        into: &Path,
    ) -> Result<(), ExtensionError> {
        if url.starts_with('-') || git_ref.is_some_and(|r| r.starts_with('-')) {
            return Err(invalid(
                Path::new(url),
                "a git URL or ref may not start with '-'",
            ));
        }
        let target = into.display().to_string();
        match git_ref {
            None => {
                self.git(
                    &["clone", "--quiet", "--depth", "1", "--", url, &target],
                    None,
                )
                .await
            }
            Some(r) => {
                self.git(
                    &["clone", "--quiet", "--no-checkout", "--", url, &target],
                    None,
                )
                .await?;
                self.git(&["checkout", "--quiet", "--detach", r], Some(into))
                    .await
            }
        }
    }

    /// Downloads or copies `entry`'s plugin into a staging folder and returns it.
    async fn fetch_plugin(
        &self,
        entry: &MarketplaceEntry,
        market: &str,
        source: &MarketplaceSource,
        staging: &Path,
    ) -> Result<PathBuf, ExtensionError> {
        let target = staging.join("plugin");
        match &entry.source {
            PluginSource::Relative(rel) => {
                let Some(root) = self.marketplace_root(market, source) else {
                    return Err(invalid(
                        rel,
                        "a marketplace fetched by URL cannot use relative plugin paths; give the plugin a git source",
                    ));
                };
                let from = crate::inside(&root, rel).ok_or_else(|| {
                    invalid(rel, "the plugin path must stay inside the marketplace")
                })?;
                copy_dir(&from, &target)?;
            }
            PluginSource::Remote(MarketplaceSource::Directory { path }) => copy_dir(path, &target)?,
            PluginSource::Remote(MarketplaceSource::Git { url, git_ref }) => {
                self.clone_repo(url, git_ref.as_deref(), &target).await?;
            }
            PluginSource::Remote(MarketplaceSource::Url { url }) => {
                // A plugin by URL is a git repository reached over https.
                crate::net::check_url(url).map_err(|e| invalid(Path::new(url), e))?;
                self.clone_repo(url, None, &target).await?;
            }
            PluginSource::Remote(_) => {
                return Err(invalid(
                    Path::new(&entry.name),
                    "this plugin source is not supported",
                ));
            }
        }
        let git = target.join(".git");
        if git.exists() {
            std::fs::remove_dir_all(&git).map_err(|e| crate::io_error(&git, &e))?;
        }
        Ok(target)
    }

    /// Checks a fetched plugin and moves it to its install folder.
    fn place(
        &self,
        fetched: &Path,
        entry: &MarketplaceEntry,
        id: &str,
        market: &str,
    ) -> Result<(PluginManifest, InstallRecord), ExtensionError> {
        let manifest = PluginManifest::load(fetched)?;
        if manifest.name != entry.name {
            return Err(invalid(
                fetched,
                format!(
                    "the plugin calls itself {:?}, the marketplace {:?}",
                    manifest.name, entry.name
                ),
            ));
        }
        let text = sign::digest_text(fetched)?;
        let sha256 = sign::sha256_hex(&text);
        if let Some(want) = &entry.sha256
            && !want.eq_ignore_ascii_case(&sha256)
        {
            return Err(invalid(
                fetched,
                format!(
                    "its files do not match the marketplace's sha256 (expected {want}, got {sha256})"
                ),
            ));
        }
        let verified = match sign::verify(fetched, id, &self.config.trusted_keys) {
            Ok(_) => true,
            Err(e) if self.config.require_signature => return Err(e),
            Err(_) => false,
        };
        let version = manifest
            .version
            .clone()
            .or_else(|| entry.version.clone())
            .unwrap_or_else(|| sha256[..12].to_owned());
        if version.is_empty()
            || !version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-+_".contains(c))
            || version.starts_with('.')
        {
            return Err(invalid(
                fetched,
                format!("version {version:?} cannot be a folder name"),
            ));
        }
        let root = self.dir.join(market).join(&entry.name).join(&version);
        replace_dir(fetched, &root)?;
        Ok((
            manifest,
            InstallRecord {
                version,
                root,
                sha256,
                verified,
            },
        ))
    }

    async fn install_entry(
        &self,
        id: &str,
    ) -> Result<(PluginManifest, InstallRecord), ExtensionError> {
        let (plugin, market) = split_id(id)?;
        let (index, source) = self.index(market).await?;
        let entry = index
            .plugins
            .iter()
            .find(|p| p.name == plugin)
            .cloned()
            .ok_or_else(|| {
                invalid(
                    Path::new(id),
                    format!("marketplace {market} has no plugin {plugin}"),
                )
            })?;
        let staging = self.staging()?;
        let result = async {
            let fetched = self.fetch_plugin(&entry, market, &source, &staging).await?;
            let store = self.clone();
            let id = id.to_owned();
            let market = market.to_owned();
            tokio::task::spawn_blocking(move || store.place(&fetched, &entry, &id, &market))
                .await
                .map_err(|e| invalid(Path::new("plugin"), e.to_string()))?
        }
        .await;
        let _ = std::fs::remove_dir_all(&staging);
        result
    }

    fn enabled_in_user_settings(&self) -> BTreeMap<String, bool> {
        let Ok(text) = std::fs::read_to_string(&self.user_settings) else {
            return BTreeMap::new();
        };
        serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("enabledPlugins").cloned())
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    fn edit_enabled(&self, id: &str, value: Option<bool>) -> Result<(), ExtensionError> {
        let path = &self.user_settings;
        let mut root = match std::fs::read_to_string(path) {
            Ok(text) if !text.trim().is_empty() => serde_json::from_str::<serde_json::Value>(&text)
                .map_err(|e| invalid(path, e.to_string()))?,
            Ok(_) => serde_json::json!({}),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
            Err(e) => return Err(crate::io_error(path, &e)),
        };
        let Some(obj) = root.as_object_mut() else {
            return Err(invalid(path, "the settings file is not a JSON object"));
        };
        let plugins = obj
            .entry("enabledPlugins")
            .or_insert_with(|| serde_json::json!({}));
        let Some(plugins) = plugins.as_object_mut() else {
            return Err(invalid(path, "enabledPlugins is not an object"));
        };
        match value {
            Some(v) => {
                plugins.insert(id.to_owned(), serde_json::Value::Bool(v));
            }
            None => {
                plugins.remove(id);
            }
        }
        if plugins.is_empty() {
            obj.remove("enabledPlugins");
        }
        write_json(path, &root)
    }

    fn installed_plugin(
        id: &str,
        record: &InstallRecord,
        enabled: &BTreeMap<String, bool>,
    ) -> Result<InstalledPlugin, ExtensionError> {
        Ok(InstalledPlugin {
            id: id.to_owned(),
            manifest: PluginManifest::load(&record.root)?,
            root: record.root.clone(),
            enabled: enabled.get(id).copied().unwrap_or(false),
            verified: record.verified,
        })
    }

    /// The installed plugins that `enabled` switches on, checked again (their files must still
    /// match the install, and the signature must verify when signatures are required). What
    /// fails is an error next to the rest.
    #[must_use]
    pub fn load_enabled(&self, enabled: &BTreeMap<String, bool>) -> crate::Loaded<PluginDir> {
        let mut out = crate::Loaded::default();
        let records = match self.records() {
            Ok(r) => r,
            Err(e) => {
                out.errors.push(e);
                return out;
            }
        };
        for (id, on) in enabled {
            if !*on {
                continue;
            }
            let Some(record) = records.get(id) else {
                out.errors.push(ExtensionError::Invalid {
                    path: self.installed_path(),
                    message: format!(
                        "plugin {id} is enabled but not installed (`manthan plugin install {id}`)"
                    ),
                });
                continue;
            };
            match self.check_installed(id, record) {
                Ok(dir) => out.items.push(dir),
                Err(e) => out.errors.push(e),
            }
        }
        out
    }

    fn check_installed(
        &self,
        id: &str,
        record: &InstallRecord,
    ) -> Result<PluginDir, ExtensionError> {
        let sha = sign::sha256_hex(&sign::digest_text(&record.root)?);
        if sha != record.sha256 {
            return Err(ExtensionError::Signature {
                plugin: id.to_owned(),
                message: "its files changed after it was installed; reinstall it".to_owned(),
            });
        }
        if self.config.require_signature {
            sign::verify(&record.root, id, &self.config.trusted_keys)?;
        }
        PluginDir::open(id, &record.root)
    }

    /// Forgets a marketplace (its installed plugins stay).
    pub fn remove_marketplace(&self, name: &str) -> Result<(), ExtensionError> {
        let path = self.known_path();
        let mut known: BTreeMap<String, KnownMarketplace> = read_json_or_default(&path)?;
        if known.remove(name).is_none() {
            return Err(invalid(
                Path::new(name),
                format!("no marketplace named {name} was added"),
            ));
        }
        write_json(&path, &known)?;
        let cache = self.cache_dir(name);
        if cache.exists() {
            std::fs::remove_dir_all(&cache).map_err(|e| crate::io_error(&cache, &e))?;
        }
        Ok(())
    }
}

#[async_trait]
impl PluginStore for FsPluginStore {
    async fn add_marketplace(
        &self,
        name: Option<String>,
        source: MarketplaceSource,
    ) -> Result<MarketplaceIndex, ExtensionError> {
        let probe = name
            .clone()
            .unwrap_or_else(|| format!(".probe-{}", unique()));
        if name.as_deref().is_some_and(|n| !valid_name(n)) {
            return Err(invalid(
                Path::new(&probe),
                "marketplace names use lower-case letters, digits and '-'",
            ));
        }
        if let Some(n) = &name {
            self.policy.check(n, &source)?;
        }
        let index = self.fetch_index(&probe, &source).await?;
        let name = name.unwrap_or_else(|| index.name.clone());
        if !valid_name(&name) {
            let _ = std::fs::remove_dir_all(self.cache_dir(&probe));
            return Err(invalid(
                Path::new(&name),
                "marketplace names use lower-case letters, digits and '-'",
            ));
        }
        if let Err(e) = self.policy.check(&name, &source) {
            let _ = std::fs::remove_dir_all(self.cache_dir(&probe));
            return Err(e);
        }
        if probe != name {
            let from = self.cache_dir(&probe);
            if from.exists() {
                replace_dir(&from, &self.cache_dir(&name))?;
            }
        }
        let path = self.known_path();
        let mut known: BTreeMap<String, KnownMarketplace> = read_json_or_default(&path)?;
        known.insert(name, KnownMarketplace { source });
        write_json(&path, &known)?;
        Ok(index)
    }

    async fn marketplaces(&self) -> Result<Vec<MarketplaceIndex>, ExtensionError> {
        let mut out = Vec::new();
        for name in self.known()?.keys() {
            out.push(self.index(name).await?.0);
        }
        Ok(out)
    }

    async fn install(&self, id: &str) -> Result<InstalledPlugin, ExtensionError> {
        let mut records = self.records()?;
        if records.contains_key(id) {
            return Err(invalid(
                Path::new(id),
                format!("{id} is already installed; use update"),
            ));
        }
        let (_, record) = self.install_entry(id).await?;
        records.insert(id.to_owned(), record.clone());
        self.save_records(&records)?;
        Self::installed_plugin(id, &record, &self.enabled_in_user_settings())
    }

    async fn update(&self, id: &str) -> Result<InstalledPlugin, ExtensionError> {
        let (_, market) = split_id(id)?;
        let mut records = self.records()?;
        let Some(old) = records.get(id).cloned() else {
            return Err(invalid(Path::new(id), format!("{id} is not installed")));
        };
        let known = self.known()?;
        if let Some(m) = known.get(market) {
            self.policy.check(market, &m.source)?;
            self.fetch_index(market, &m.source).await?;
        }
        let (_, record) = self.install_entry(id).await?;
        if record.root != old.root && old.root.exists() {
            std::fs::remove_dir_all(&old.root).map_err(|e| crate::io_error(&old.root, &e))?;
        }
        records.insert(id.to_owned(), record.clone());
        self.save_records(&records)?;
        Self::installed_plugin(id, &record, &self.enabled_in_user_settings())
    }

    async fn uninstall(&self, id: &str) -> Result<(), ExtensionError> {
        let (plugin, market) = split_id(id)?;
        let mut records = self.records()?;
        if records.remove(id).is_none() {
            return Err(invalid(Path::new(id), format!("{id} is not installed")));
        }
        let folder = self.dir.join(market).join(plugin);
        if folder.exists() {
            std::fs::remove_dir_all(&folder).map_err(|e| crate::io_error(&folder, &e))?;
        }
        self.save_records(&records)?;
        self.edit_enabled(id, None)
    }

    async fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), ExtensionError> {
        split_id(id)?;
        if enabled && !self.records()?.contains_key(id) {
            return Err(invalid(Path::new(id), format!("{id} is not installed")));
        }
        self.edit_enabled(id, Some(enabled))
    }

    async fn installed(&self) -> Result<Vec<InstalledPlugin>, ExtensionError> {
        let enabled = self.enabled_in_user_settings();
        self.records()?
            .iter()
            .map(|(id, record)| Self::installed_plugin(id, record, &enabled))
            .collect()
    }
}

/// `<plugin>@<marketplace>` → (plugin, marketplace).
pub fn split_id(id: &str) -> Result<(&str, &str), ExtensionError> {
    match id.split_once('@') {
        Some((p, m)) if valid_name(p) && valid_name(m) => Ok((p, m)),
        _ => Err(invalid(
            Path::new(id),
            "plugins are named <plugin>@<marketplace>",
        )),
    }
}

fn unique() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{nanos:x}-{}", N.fetch_add(1, Ordering::Relaxed))
}

fn read_index(path: &Path) -> Result<MarketplaceIndex, ExtensionError> {
    let text = crate::read_text(path)?;
    parse_index(&text, path)
}

fn parse_index(text: &str, path: &Path) -> Result<MarketplaceIndex, ExtensionError> {
    let index: MarketplaceIndex =
        serde_json::from_str(text).map_err(|e| invalid(path, e.to_string()))?;
    if !valid_name(&index.name) {
        return Err(invalid(
            path,
            format!(
                "marketplace name {:?}: lower-case letters, digits and '-'",
                index.name
            ),
        ));
    }
    if let Some(bad) = index.plugins.iter().find(|p| !valid_name(&p.name)) {
        return Err(invalid(
            path,
            format!(
                "plugin name {:?}: lower-case letters, digits and '-'",
                bad.name
            ),
        ));
    }
    Ok(index)
}

fn read_json_or_default<T: for<'de> Deserialize<'de> + Default>(
    path: &Path,
) -> Result<T, ExtensionError> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(T::default()),
        Ok(text) => serde_json::from_str(&text).map_err(|e| invalid(path, e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(crate::io_error(path, &e)),
    }
}

/// Writes JSON through a temporary file and a rename, so a crash never leaves half a file.
fn write_json(path: &Path, value: &impl Serialize) -> Result<(), ExtensionError> {
    let text = serde_json::to_string_pretty(value).map_err(|e| invalid(path, e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| crate::io_error(parent, &e))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", unique()));
    std::fs::write(&tmp, format!("{text}\n")).map_err(|e| crate::io_error(&tmp, &e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        crate::io_error(path, &e)
    })
}

/// Moves `from` to `to`, replacing what is there.
fn replace_dir(from: &Path, to: &Path) -> Result<(), ExtensionError> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| crate::io_error(parent, &e))?;
    }
    if to.exists() {
        std::fs::remove_dir_all(to).map_err(|e| crate::io_error(to, &e))?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Another file system: copy, then remove.
    copy_dir(from, to)?;
    std::fs::remove_dir_all(from).map_err(|e| crate::io_error(from, &e))
}

/// Copies a folder; symlinks are refused (`.git` is skipped).
fn copy_dir(from: &Path, to: &Path) -> Result<(), ExtensionError> {
    let meta = std::fs::symlink_metadata(from).map_err(|e| crate::io_error(from, &e))?;
    if !meta.is_dir() {
        return Err(invalid(from, "not a folder"));
    }
    std::fs::create_dir_all(to).map_err(|e| crate::io_error(to, &e))?;
    for entry in std::fs::read_dir(from).map_err(|e| crate::io_error(from, &e))? {
        let entry = entry.map_err(|e| crate::io_error(from, &e))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| crate::io_error(&path, &e))?;
        let target = to.join(entry.file_name());
        if meta.file_type().is_symlink() {
            return Err(invalid(&path, "plugins may not contain symbolic links"));
        } else if meta.is_dir() {
            if entry.file_name() != ".git" {
                copy_dir(&path, &target)?;
            }
        } else if meta.is_file() {
            std::fs::copy(&path, &target).map_err(|e| crate::io_error(&path, &e))?;
        }
    }
    Ok(())
}
