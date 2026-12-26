//! `[[models]]` → `models` rows, and models → the defaults of their `models.<name>.*` flags.

use std::path::Path;
use std::time::Duration;

use manthan_config::duration::format_duration;
use manthan_config::{Config, ModelConfig};
use manthan_db::{ModelRow, ModelSettings, ModelSource, NewModel};
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use crate::ModelFlagDefaults;

const MIB: u64 = 1024 * 1024;
/// KV-cache memory per context token, f16. A rough figure, computed rather than measured: 8 KV
/// heads of 128 values need 4 KiB per layer, so 28 to 36 layers need 112 to 144 KiB. Set
/// `memory_estimate_mb` for models that differ.
const KV_BYTES_PER_TOKEN: u64 = 128 * 1024;

impl ModelFlagDefaults {
    /// Default of `models.<name>.<leaf>`.
    pub(crate) fn value(&self, leaf: &str) -> Option<Value> {
        Some(match leaf {
            "enabled" => self.enabled.into(),
            "allowed_plans" => self.allowed_plans.clone().into(),
            "load_mode" => serde_json::to_value(self.load_mode).ok()?,
            "idle_unload" => format_duration(self.idle_unload).into(),
            "max_context" => self.max_context.into(),
            _ => return None,
        })
    }
}

impl From<&ModelRow> for ModelFlagDefaults {
    fn from(row: &ModelRow) -> Self {
        Self {
            name: row.name.clone(),
            enabled: row.enabled,
            allowed_plans: row.allowed_plans.clone(),
            load_mode: row.load_mode,
            idle_unload: Duration::from_millis(row.idle_unload_ms),
            max_context: row.max_context,
        }
    }
}

impl From<&ModelConfig> for ModelFlagDefaults {
    fn from(model: &ModelConfig) -> Self {
        Self {
            name: model.name.clone(),
            enabled: model.enabled,
            allowed_plans: model.allowed_plans.clone(),
            load_mode: model.load_mode,
            idle_unload: model.idle_unload,
            max_context: max_context(model),
        }
    }
}

fn max_context(model: &ModelConfig) -> u32 {
    model.max_context.unwrap_or(model.ctx_size).max(1)
}

/// The arguments of `ModelRepo::sync_config` for the configured models: the rows to upsert by
/// name, and `(alias, model name)` pairs. Looks up file sizes under `backends.models_dir` for the
/// memory estimate.
pub fn models_from_config(
    config: &Config,
    now: UnixMillis,
) -> (Vec<NewModel>, Vec<(String, String)>) {
    let dir = &config.backends.models_dir;
    let rows = config.models.iter().map(|m| {
        let files = [&m.path, &m.mmproj_path];
        let bytes = files.into_iter().flatten().map(|f| file_size(dir, f)).sum();
        new_model(m, bytes, now)
    });
    let aliases = config
        .models
        .iter()
        .flat_map(|m| m.aliases.iter().map(|a| (a.clone(), m.name.clone())));
    (rows.collect(), aliases.collect())
}

/// A missing file counts as 0; loading the model reports it properly.
fn file_size(dir: &Path, file: &Path) -> u64 {
    std::fs::metadata(dir.join(file)).map_or(0, |m| m.len())
}

fn new_model(m: &ModelConfig, file_bytes: u64, now: UnixMillis) -> NewModel {
    let text = |p: &std::path::PathBuf| p.to_string_lossy().into_owned();
    NewModel {
        id: Uuid::now_v7(),
        name: m.name.clone(),
        display_name: m.display_name.clone().unwrap_or_else(|| m.name.clone()),
        source: ModelSource::Config,
        backend: m.backend,
        capabilities: m.capabilities.clone(),
        path: m.path.as_ref().map(text),
        sha256: m.sha256.as_ref().map(|s| s.to_lowercase()),
        mmproj_path: m.mmproj_path.as_ref().map(text),
        mmproj_sha256: m.mmproj_sha256.as_ref().map(|s| s.to_lowercase()),
        url: m.url.as_ref().map(ToString::to_string),
        settings: ModelSettings {
            parallel: m.parallel,
            gpu_layers: m.gpu_layers,
            cache_type_k: m.cache_type_k.clone(),
            cache_type_v: m.cache_type_v.clone(),
            jinja: m.jinja,
            pooling: m.pooling,
            extra_args: m.extra_args.clone(),
            api_key_env: m.api_key_env.clone(),
            origin: None,
            shards: Vec::new(),
            engine: m.engine,
            tool_call_format: m.tool_call_format,
            fallbacks: m.fallbacks.clone(),
            lora_adapters: m.lora_adapters.clone(),
        },
        ctx_size: m.ctx_size,
        max_context: max_context(m),
        max_output_tokens: m.max_output_tokens,
        load_mode: m.load_mode,
        idle_unload_ms: u64::try_from(m.idle_unload.as_millis()).unwrap_or(u64::MAX),
        memory_estimate_mb: m
            .memory_estimate_mb
            .unwrap_or_else(|| estimate_memory_mb(file_bytes, kv_tokens(m.ctx_size, m.parallel))),
        allowed_plans: m.allowed_plans.clone(),
        enabled: m.enabled,
        owned_by: m.owned_by.clone(),
        created_at: now,
    }
}

/// The tokens of KV cache a model needs: its per-request window for each of its slots.
#[must_use]
pub fn kv_tokens(ctx_size: u32, parallel: u32) -> u32 {
    ctx_size.saturating_mul(parallel.max(1))
}

/// File size × 1.2 plus the KV cache for `ctx_size` tokens in all (config.md); pass
/// [`kv_tokens`] for a model with several slots. 0 = unknown, when there is no local file.
/// Also the catalog's `memory_estimate_mb` (api.md § Model catalog).
pub fn estimate_memory_mb(file_bytes: u64, ctx_size: u32) -> u32 {
    if file_bytes == 0 {
        return 0;
    }
    let weights = file_bytes / 5 * 6;
    let total = weights.saturating_add(u64::from(ctx_size) * KV_BYTES_PER_TOKEN);
    u32::try_from(total.div_ceil(MIB))
        .ok()
        .and_then(|mb| i32::try_from(mb).ok())
        .map_or(i32::MAX.unsigned_abs(), i32::unsigned_abs)
}

#[cfg(test)]
mod tests {
    use manthan_config::{LoadOptions, load};
    use manthan_protocol::manthan::admin::LoadMode;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    use super::*;

    #[test]
    fn config_models_become_rows_aliases_and_flag_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manthan.toml");
        let toml = format!(
            "[backends]\nmodels_dir = {:?}\n[[models]]\nname = \"a.b\"\nbackend = \"llama_server\"\n\
             path = \"a.gguf\"\nsha256 = \"{}\"\naliases = [\"fast\"]\nload_mode = \"always\"\n\
             [[models]]\nname = \"m\"\nbackend = \"mock\"\nmemory_estimate_mb = 7\nmax_context = 5\n",
            dir.path(),
            "AB".repeat(32),
        );
        std::fs::write(&path, toml).unwrap();
        std::fs::write(dir.path().join("a.gguf"), vec![0; 5 << 20]).unwrap();
        let options = LoadOptions {
            path: Some(path),
            ..LoadOptions::default()
        };
        let config = load(&options).unwrap().config;
        let (rows, aliases) = models_from_config(&config, UnixMillis(9));
        assert_eq!(aliases, [("fast".to_owned(), "a.b".to_owned())]);
        let a = &rows[0];
        assert_eq!(a.display_name, "a.b");
        assert_eq!(a.sha256, Some("ab".repeat(32)));
        // Two slots by default, each with the whole 8192-token window.
        assert_eq!(a.max_context, 8192);
        assert_eq!(a.memory_estimate_mb, 6 + 2 * 1024);
        assert_eq!((rows[1].memory_estimate_mb, rows[1].max_context), (7, 5));

        let d = ModelFlagDefaults::from(&config.models[0]);
        assert_eq!(d.load_mode, LoadMode::Always);
        assert_eq!(d.value("idle_unload"), Some(json!("10m")));
        assert_eq!(d.value("load_mode"), Some(json!("always")));
    }
}
