//! The local Ollama store, read only (T-CAT-06). Manifests live at
//! `<dir>/manifests/registry.ollama.ai/<namespace>/<name>/<tag>`; layers name blobs
//! `<dir>/blobs/sha256-<64 hex>`. Symlinks are refused; nothing is ever written here.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::CatalogError;
use crate::gguf::{read_header, supported_version};
use crate::names::{is_sha256, valid_ollama_segment};

const REGISTRY: &str = "registry.ollama.ai";
const MODEL: &str = "application/vnd.ollama.image.model";
const PROJECTOR: &str = "application/vnd.ollama.image.projector";
const LICENSE: &str = "application/vnd.ollama.image.license";

/// The store directory: config, else `$OLLAMA_MODELS`, else `~/.ollama/models`.
pub fn store_dir(configured: &Path) -> Option<PathBuf> {
    if !configured.as_os_str().is_empty() {
        return Some(configured.to_owned());
    }
    if let Some(dir) = std::env::var_os("OLLAMA_MODELS").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    home(|k| std::env::var_os(k)).map(|h| h.join(".ollama").join("models"))
}

/// The home directory: `HOME`, else (Windows) `USERPROFILE`. Empty values are ignored.
fn home(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|k| var(k).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// A layer: blob digest (hex) and size.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Layer {
    pub digest: String,
    pub size: u64,
}

/// One manifest in the store (api.md OllamaModel).
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OllamaModel {
    pub object: &'static str,
    pub ollama_name: String,
    pub tag: String,
    pub namespace: String,
    pub size: u64,
    pub digest: Option<String>,
    pub projector: Option<Layer>,
    pub license: Option<String>,
    pub format: Option<&'static str>,
    pub gguf_version: Option<u32>,
    pub architecture: Option<String>,
    pub compatible: bool,
    pub note: Option<String>,
    #[serde(skip)]
    pub model_layer: Option<Layer>,
}

fn regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

fn real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

/// The blob path of a `sha256:<hex>` digest.
pub fn blob_path(dir: &Path, hex: &str) -> PathBuf {
    dir.join("blobs").join(format!("sha256-{hex}"))
}

fn digest_hex(layer: &Value) -> Option<String> {
    let d = layer["digest"].as_str()?.strip_prefix("sha256:")?;
    is_sha256(d).then(|| d.to_owned())
}

fn layer(manifest: &Value, media: &str) -> Option<Layer> {
    let l = manifest["layers"]
        .as_array()?
        .iter()
        .find(|l| l["mediaType"] == media)?;
    Some(Layer {
        digest: digest_hex(l)?,
        size: l["size"].as_u64()?,
    })
}

/// Reads one manifest and inspects its model blob.
pub fn read_model(
    dir: &Path,
    namespace: &str,
    name: &str,
    tag: &str,
) -> Result<OllamaModel, CatalogError> {
    if ![namespace, name, tag]
        .iter()
        .all(|s| valid_ollama_segment(s))
    {
        return Err(CatalogError::invalid(
            "ollama_name",
            "Ollama names are letters, digits, '.', '_' and '-'.",
        ));
    }
    let manifests = dir.join("manifests").join(REGISTRY);
    let path = manifests.join(namespace).join(name).join(tag);
    if ![
        &manifests,
        &manifests.join(namespace),
        &manifests.join(namespace).join(name),
    ]
    .iter()
    .all(|d| real_dir(d))
        || !regular_file(&path)
    {
        return Err(CatalogError::NotFound);
    }
    let text = std::fs::read(&path).map_err(|_| CatalogError::NotFound)?;
    if text.len() > 1 << 20 {
        return Err(CatalogError::Incompatible(
            "the manifest is too large".to_owned(),
        ));
    }
    let manifest: Value = serde_json::from_slice(&text)
        .map_err(|_| CatalogError::Incompatible("the manifest is not JSON".to_owned()))?;
    let model_layer = layer(&manifest, MODEL);
    let projector = layer(&manifest, PROJECTOR);
    let license = layer(&manifest, LICENSE).and_then(|l| {
        let blob = blob_path(dir, &l.digest);
        if !regular_file(&blob) {
            return None;
        }
        let mut text = String::new();
        File::open(blob)
            .ok()?
            .take(4096)
            .read_to_string(&mut text)
            .ok()?;
        let text: String = text.trim().chars().take(200).collect();
        (!text.is_empty()).then_some(text)
    });
    let display = if namespace == "library" {
        name.to_owned()
    } else {
        format!("{namespace}/{name}")
    };
    let mut model = OllamaModel {
        object: "ollama_model",
        ollama_name: display,
        tag: tag.to_owned(),
        namespace: namespace.to_owned(),
        size: model_layer.as_ref().map_or(0, |l| l.size),
        digest: model_layer.as_ref().map(|l| format!("sha256:{}", l.digest)),
        projector,
        license,
        format: None,
        gguf_version: None,
        architecture: None,
        compatible: false,
        note: None,
        model_layer: model_layer.clone(),
    };
    let Some(layer) = model_layer else {
        model.note = Some("the manifest has no model layer".to_owned());
        return Ok(model);
    };
    let blob = blob_path(dir, &layer.digest);
    if !regular_file(&blob) {
        model.note = Some("the model blob is missing or is not a regular file".to_owned());
        return Ok(model);
    }
    let header = File::open(&blob)
        .ok()
        .and_then(|f| read_header(&mut BufReader::new(f)));
    match header {
        None => model.note = Some("the model blob is not GGUF".to_owned()),
        Some(h) => {
            model.format = Some("gguf");
            model.gguf_version = Some(h.version);
            model.architecture = h.architecture;
            if supported_version(h.version) {
                model.compatible = true;
            } else {
                model.note = Some(format!(
                    "GGUF version {} is not readable by llama.cpp",
                    h.version
                ));
            }
        }
    }
    Ok(model)
}

/// Every manifest in the store; `None` when the store does not exist.
pub fn list(dir: &Path) -> Option<Vec<OllamaModel>> {
    let root = dir.join("manifests").join(REGISTRY);
    if !real_dir(dir) || !real_dir(&root) {
        return None;
    }
    let names = |p: &Path| -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| valid_ollama_segment(n))
            .collect();
        out.sort();
        out
    };
    let mut models = Vec::new();
    for ns in names(&root) {
        for name in names(&root.join(&ns)) {
            for tag in names(&root.join(&ns).join(&name)) {
                if let Ok(m) = read_model(dir, &ns, &name, &tag) {
                    models.push(m);
                }
            }
        }
    }
    Some(models)
}

/// `name`, `ns/name`, `name:tag` or `ns/name:tag` (a separate `tag` wins when given).
pub fn parse_name(text: &str, tag: Option<&str>) -> Result<(String, String, String), CatalogError> {
    let (path, inline_tag) = match text.split_once(':') {
        Some((p, t)) => (p, Some(t)),
        None => (text, None),
    };
    let (ns, name) = path.split_once('/').unwrap_or(("library", path));
    let tag = tag.or(inline_tag).unwrap_or("latest");
    if ![ns, name, tag].iter().all(|s| valid_ollama_segment(s)) {
        return Err(CatalogError::invalid(
            "ollama_name",
            "Ollama names are letters, digits, '.', '_' and '-'.",
        ));
    }
    Ok((ns.to_owned(), name.to_owned(), tag.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_falls_back_to_userprofile() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).into())
            }
        };
        assert_eq!(
            home(env(&[("HOME", "/h"), ("USERPROFILE", "C:/u")])),
            Some(PathBuf::from("/h"))
        );
        assert_eq!(
            home(env(&[("HOME", ""), ("USERPROFILE", "C:/u")])),
            Some(PathBuf::from("C:/u"))
        );
        assert_eq!(home(env(&[])), None);
    }
}
