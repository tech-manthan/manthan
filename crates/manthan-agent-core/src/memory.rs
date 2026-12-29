//! Memory beyond the `AGENTS.md` files (ARCHITECTURE-PLAN §10.3): org memory pushed by the
//! server, the auto-memory directory with its `MEMORY.md` index and the `memory` tool that
//! writes it, and optional semantic recall through the server's embeddings.
//!
//! - **Org memory** (`[memory] org_memory`): text the client got from the server flag
//!   `agent.memory.org_memory` ([`CoreAgent::with_org_memory`]), first in the context.
//! - **Auto memory** (`[memory] auto_memory`): `<home>/projects/<key>/memory/`, one fact per
//!   Markdown file with a `name` and `description` header, and `MEMORY.md` listing them. The
//!   index (cut at `index_max_bytes`) is part of the stable prefix; files are read on demand
//!   with the tool.
//! - **Semantic recall** (`[memory] semantic_recall` with `embedding_model`): the auto-memory
//!   files and the Markdown files under `recall_dirs` are cut into chunks and embedded once
//!   (cached by digest in the session index); each user message is embedded and the closest
//!   chunks not shown yet are attached to it, so the prefix stays stable.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::{PermissionTarget, ToolKind, ToolOutput, UserContent};
use manthan_store::{ManthanHome, MemoryFile, MemoryScope, ProjectKey};
use manthan_tools::{Tool, ToolContext, ToolError};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::CoreAgent;
use crate::thread::{Inner, Shared, ThreadState};

/// The index file of the auto-memory directory.
pub const INDEX_FILE: &str = "MEMORY.md";
/// Most memory files the tool keeps per project.
const MAX_FILES: usize = 200;
/// Largest memory file the tool writes, in bytes.
const MAX_CONTENT_BYTES: usize = 16 * 1024;
/// Longest name and description.
const MAX_NAME_CHARS: usize = 80;
const MAX_DESCRIPTION_CHARS: usize = 200;
/// Longest chunk embedded for recall, in characters.
const CHUNK_CHARS: usize = 1_500;
/// Inputs per embeddings request.
const EMBED_BATCH: usize = 32;
/// Largest file read for recall.
const MAX_RECALL_FILE_BYTES: u64 = 256 * 1024;
/// Directory depth walked under each of `recall_dirs`.
const MAX_RECALL_DEPTH: usize = 8;

impl CoreAgent {
    /// Org memory: text every session of this agent gets first in its context (the server
    /// flag `agent.memory.org_memory`). Used only when `[memory] org_memory` is on.
    #[must_use]
    pub fn with_org_memory(self, text: impl Into<String>) -> Self {
        let text = text.into();
        let mut shared = Shared::clone(&self.shared);
        shared.org_memory = (!text.trim().is_empty()).then_some(text);
        Self {
            shared: Arc::new(shared),
        }
    }
}

/// The memory tool when auto memory is on.
pub(crate) fn tools(config: &crate::AgentConfig, home: &ManthanHome) -> Vec<Arc<dyn Tool>> {
    if config.memory.auto_memory {
        vec![Arc::new(MemoryTool { home: home.clone() })]
    } else {
        Vec::new()
    }
}

/// Adds org memory (first) and the auto-memory index (after the project's files) to the
/// memory files a session starts with. Problems are warnings.
pub(crate) fn session_files(
    shared: &Shared,
    project_root: &Path,
    files: &mut Vec<MemoryFile>,
    warnings: &mut Vec<String>,
) {
    let config = &shared.deps.config.memory;
    if config.org_memory
        && let Some(text) = &shared.org_memory
    {
        files.insert(
            0,
            MemoryFile {
                scope: MemoryScope::Org,
                path: PathBuf::from("agent.memory.org_memory"),
                content: text.clone(),
            },
        );
    }
    if !config.auto_memory {
        return;
    }
    let dir = shared
        .deps
        .home
        .auto_memory_dir(&ProjectKey::for_root(project_root));
    let path = dir.join(INDEX_FILE);
    let limit = usize::try_from(config.index_max_bytes).unwrap_or(usize::MAX);
    match read_at_most(&path, limit) {
        Ok(None) => {}
        Ok(Some(mut text)) => {
            if text.len() > limit {
                let mut cut = limit;
                while !text.is_char_boundary(cut) {
                    cut -= 1;
                }
                text.truncate(cut);
                let _ = write!(
                    text,
                    "\n<!-- index cut at {limit} bytes (memory.index_max_bytes); list it with \
                     the memory tool -->\n"
                );
            }
            files.push(MemoryFile {
                scope: MemoryScope::Auto,
                path,
                content: text,
            });
        }
        Err(e) => warnings.push(format!("could not read {}: {e}", path.display())),
    }
}

/// A file's text if it exists, reading at most `limit + 1` bytes.
fn read_at_most(path: &Path, limit: usize) -> std::io::Result<Option<String>> {
    use std::io::Read as _;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

// ---- the memory tool ---------------------------------------------------------------------

const DESCRIPTION: &str = "Remember facts across sessions in this project's memory \
directory. Save one fact per entry: a user preference, feedback on how to work, or a project \
fact that is not obvious from the code. `save` writes (or replaces) an entry with a short \
`name`, a one-line `description` (shown in the memory index you always see) and the \
`content`; `view` reads one; `delete` removes one that is wrong or outdated; `list` shows the \
index. Do not save secrets, passwords, keys or anything the user asked you to forget.";

/// The `memory` tool.
struct MemoryTool {
    home: ManthanHome,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Save,
    View,
    Delete,
    List,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MemoryInput {
    action: Action,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    content: Option<String>,
}

fn parse(input: &serde_json::Value) -> Result<MemoryInput, ToolError> {
    serde_json::from_value(input.clone()).map_err(|e| ToolError::InvalidInput(e.to_string()))
}

fn ok(text: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: text.into(),
        is_error: false,
        truncation: None,
        images: Vec::new(),
    }
}

fn refuse(text: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: text.into(),
        is_error: true,
        truncation: None,
        images: Vec::new(),
    }
}

/// The file name of an entry: lowercase letters, digits and `-`, at most 60 of them.
pub(crate) fn slug(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out: String = out.trim_end_matches('-').chars().take(60).collect();
    let out = out.trim_end_matches('-').to_owned();
    (!out.is_empty()).then_some(out)
}

/// One line: control characters and line breaks become spaces.
fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_control())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `name` and `description` from an entry's header.
fn header_of(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    let mut name = None;
    let mut description = None;
    for line in rest[..end].lines() {
        if let Some(v) = line.strip_prefix("name:") {
            name = Some(v.trim().to_owned());
        } else if let Some(v) = line.strip_prefix("description:") {
            description = Some(v.trim().to_owned());
        }
    }
    Some((name?, description.unwrap_or_default()))
}

/// The entries of `dir`: (file name, name, description), sorted by file name.
fn entries(dir: &Path) -> std::io::Result<Vec<(String, String, String)>> {
    let mut out = Vec::new();
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for entry in read {
        let entry = entry?;
        let file = entry.file_name().to_string_lossy().into_owned();
        if file == INDEX_FILE
            || !std::path::Path::new(&file)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let Some(text) = read_at_most(&entry.path(), MAX_CONTENT_BYTES + 1024)? else {
            continue;
        };
        let (name, description) = header_of(&text)
            .unwrap_or_else(|| (file.trim_end_matches(".md").to_owned(), String::new()));
        out.push((file, name, description));
    }
    out.sort();
    Ok(out)
}

/// Rewrites `MEMORY.md` from the entries.
fn write_index(dir: &Path) -> std::io::Result<()> {
    let mut text = String::from(
        "# Memory index\n\nFacts saved in earlier sessions; read one with the memory tool \
         (`view` and its name).\n\n",
    );
    for (file, name, description) in entries(dir)? {
        let _ = writeln!(text, "- [{name}]({file}): {description}");
    }
    std::fs::write(dir.join(INDEX_FILE), text)
}

impl MemoryTool {
    fn dir(&self, ctx: &ToolContext) -> PathBuf {
        self.home
            .auto_memory_dir(&ProjectKey::for_root(&ctx.project_root))
    }

    #[allow(clippy::too_many_lines)] // one arm per action
    fn run_sync(&self, input: MemoryInput, dir: &Path) -> Result<ToolOutput, ToolError> {
        let internal = |e: std::io::Error| ToolError::Internal(e.to_string());
        let named = |name: &Option<String>| -> Result<(String, PathBuf), ToolOutput> {
            let name = name.as_deref().map(one_line).unwrap_or_default();
            if name.is_empty() {
                return Err(refuse("Give the entry a `name`."));
            }
            if name.chars().count() > MAX_NAME_CHARS {
                return Err(refuse(format!(
                    "The name is longer than {MAX_NAME_CHARS} characters."
                )));
            }
            let Some(slug) = slug(&name) else {
                return Err(refuse("The name needs at least one letter or digit."));
            };
            Ok((name, dir.join(format!("{slug}.md"))))
        };
        match input.action {
            Action::List => {
                let list = entries(dir).map_err(internal)?;
                if list.is_empty() {
                    return Ok(ok("The memory is empty."));
                }
                let mut text = String::new();
                for (file, name, description) in list {
                    let _ = writeln!(text, "- {name} ({file}): {description}");
                }
                Ok(ok(text.trim_end().to_owned()))
            }
            Action::View => {
                let (name, path) = match named(&input.name) {
                    Ok(v) => v,
                    Err(out) => return Ok(out),
                };
                match read_at_most(&path, MAX_CONTENT_BYTES + 1024).map_err(internal)? {
                    Some(text) => Ok(ok(text)),
                    None => Ok(refuse(format!(
                        "There is no memory entry named {name:?}; `list` shows them."
                    ))),
                }
            }
            Action::Delete => {
                let (name, path) = match named(&input.name) {
                    Ok(v) => v,
                    Err(out) => return Ok(out),
                };
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Ok(refuse(format!("There is no memory entry named {name:?}.")));
                    }
                    Err(e) => return Err(internal(e)),
                }
                write_index(dir).map_err(internal)?;
                Ok(ok(format!("Deleted the memory entry {name:?}.")))
            }
            Action::Save => {
                let (name, path) = match named(&input.name) {
                    Ok(v) => v,
                    Err(out) => return Ok(out),
                };
                let description = input
                    .description
                    .as_deref()
                    .map(one_line)
                    .unwrap_or_default();
                if description.is_empty() {
                    return Ok(refuse("Give the entry a one-line `description`."));
                }
                if description.chars().count() > MAX_DESCRIPTION_CHARS {
                    return Ok(refuse(format!(
                        "The description is longer than {MAX_DESCRIPTION_CHARS} characters."
                    )));
                }
                let content = input.content.unwrap_or_default();
                if content.trim().is_empty() {
                    return Ok(refuse("Give the entry its `content`."));
                }
                if content.len() > MAX_CONTENT_BYTES {
                    return Ok(refuse(format!(
                        "The content is longer than {MAX_CONTENT_BYTES} bytes; save the fact, \
                         not a document."
                    )));
                }
                let exists = path.is_file();
                if !exists && entries(dir).map_err(internal)?.len() >= MAX_FILES {
                    return Ok(refuse(format!(
                        "The memory holds {MAX_FILES} entries; delete outdated ones first."
                    )));
                }
                self.home
                    .ensure_private_dir(dir)
                    .map_err(|e| ToolError::Internal(e.to_string()))?;
                let text = format!(
                    "---\nname: {name}\ndescription: {description}\n---\n\n{}\n",
                    content.trim_end()
                );
                std::fs::write(&path, text).map_err(internal)?;
                write_index(dir).map_err(internal)?;
                Ok(ok(format!(
                    "{} the memory entry {name:?}.",
                    if exists { "Updated" } else { "Saved" }
                )))
            }
        }
    }
}

#[async_trait]
impl Tool for MemoryTool {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["save", "view", "delete", "list"],
                           "description": "What to do."},
                "name": {"type": "string", "description": "The entry's short name (save, view, delete)."},
                "description": {"type": "string", "description": "One line for the index (save)."},
                "content": {"type": "string", "description": "The fact, in Markdown (save)."}
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Internal
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        parse(input)?;
        Ok(PermissionTarget::None)
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let input = parse(&input)?;
        let dir = self.dir(&ctx);
        let tool = Self {
            home: self.home.clone(),
        };
        tokio::task::spawn_blocking(move || tool.run_sync(input, &dir))
            .await
            .map_err(|e| ToolError::Internal(e.to_string()))?
    }
}

// ---- semantic recall ---------------------------------------------------------------------

/// What recall keeps per thread.
#[derive(Default)]
pub(crate) struct Recall {
    /// The embedded chunks, once built.
    corpus: Option<Vec<Chunk>>,
    /// Chunks attached already (by digest).
    shown: HashSet<String>,
    /// Recall failed once; it stays off for the thread.
    off: bool,
}

struct Chunk {
    source: PathBuf,
    text: String,
    digest: String,
    vector: Vec<f32>,
}

fn digest(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

/// Cosine similarity; 0 for vectors of different length or no length.
pub(crate) fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0_f32, 0.0_f32, 0.0_f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    dot / (na.sqrt() * nb.sqrt())
}

/// `text` cut at paragraph breaks into chunks of at most [`CHUNK_CHARS`] characters (a longer
/// paragraph is cut at character boundaries).
pub(crate) fn chunks(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for para in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let para: Vec<char> = para.chars().collect();
        for piece in para.chunks(CHUNK_CHARS) {
            let piece: String = piece.iter().collect();
            if !current.is_empty()
                && current.chars().count() + piece.chars().count() + 2 > CHUNK_CHARS
            {
                out.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(&piece);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// The Markdown files recall reads: the auto-memory entries, then those under `recall_dirs`.
fn corpus_files(inner: &Inner) -> Vec<PathBuf> {
    let config = &inner.deps().config.memory;
    let max = usize::try_from(config.recall_max_files).unwrap_or(usize::MAX);
    let mut files = Vec::new();
    if config.auto_memory {
        let dir = inner
            .deps()
            .home
            .auto_memory_dir(&ProjectKey::for_root(&inner.project_root));
        if let Ok(list) = entries(&dir) {
            files.extend(list.into_iter().map(|(file, _, _)| dir.join(file)));
        }
    }
    for dir in &config.recall_dirs {
        let dir = if dir.is_absolute() {
            dir.clone()
        } else {
            inner.project_root.join(dir)
        };
        walk(&dir, 0, &mut files, max);
    }
    files.truncate(max);
    files
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, max: usize) {
    if depth > MAX_RECALL_DEPTH || out.len() >= max {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut list: Vec<_> = read.filter_map(Result::ok).collect();
    list.sort_by_key(std::fs::DirEntry::file_name);
    for entry in list {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, depth + 1, out, max);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            out.push(path);
        }
        if out.len() >= max {
            return;
        }
    }
}

/// `provider/model` of the embedding model.
fn embedding_model(inner: &Inner) -> Option<(String, String)> {
    let config = &inner.deps().config.memory;
    if !config.semantic_recall {
        return None;
    }
    let (provider, model) = config.embedding_model.as_deref()?.split_once('/')?;
    Some((provider.to_owned(), model.to_owned()))
}

async fn embed_all(
    inner: &Inner,
    provider: &dyn manthan_providers::ModelProvider,
    model: &str,
    texts: &[String],
) -> Result<Vec<Vec<f32>>, String> {
    let sessions = &inner.deps().sessions;
    let mut out: Vec<Option<Vec<f32>>> = Vec::with_capacity(texts.len());
    let mut missing = Vec::new();
    for (n, text) in texts.iter().enumerate() {
        let cached = sessions
            .cached_embedding(model, &digest(text))
            .await
            .unwrap_or(None);
        if cached.is_none() {
            missing.push(n);
        }
        out.push(cached);
    }
    for batch in missing.chunks(EMBED_BATCH) {
        let inputs: Vec<String> = batch.iter().map(|&n| texts[n].clone()).collect();
        let vectors = provider
            .embed(model, &inputs)
            .await
            .map_err(|e| e.to_string())?;
        if vectors.len() != inputs.len() {
            return Err(format!(
                "{} embeddings for {} texts",
                vectors.len(),
                inputs.len()
            ));
        }
        for (&n, vector) in batch.iter().zip(vectors) {
            let at = inner.deps().clock.now();
            if let Err(e) = sessions
                .cache_embedding(model, &digest(&texts[n]), &vector, at)
                .await
            {
                tracing::debug!(error = %e, "embedding not cached");
            }
            out[n] = Some(vector);
        }
    }
    out.into_iter()
        .map(|v| v.ok_or_else(|| "an embedding is missing".to_owned()))
        .collect()
}

async fn build_corpus(
    inner: &Inner,
    provider: &dyn manthan_providers::ModelProvider,
    model: &str,
) -> Result<Vec<Chunk>, String> {
    let files = corpus_files(inner);
    let mut pieces: Vec<(PathBuf, String)> = Vec::new();
    for file in files {
        let Ok(meta) = std::fs::metadata(&file) else {
            continue;
        };
        if meta.len() > MAX_RECALL_FILE_BYTES {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for chunk in chunks(&text) {
            pieces.push((file.clone(), chunk));
        }
    }
    let texts: Vec<String> = pieces.iter().map(|(_, t)| t.clone()).collect();
    let vectors = embed_all(inner, provider, model, &texts).await?;
    Ok(pieces
        .into_iter()
        .zip(vectors)
        .map(|((source, text), vector)| Chunk {
            digest: digest(&text),
            source,
            text,
            vector,
        })
        .collect())
}

/// The recalled chunks to attach to a user message (empty when recall is off or nothing is
/// close enough). A failure turns recall off for the thread, with one warning.
pub(crate) async fn recall(
    inner: &Inner,
    state: &mut ThreadState,
    content: &[UserContent],
) -> Vec<String> {
    if state.recall.off {
        return Vec::new();
    }
    let Some((provider_name, model)) = embedding_model(inner) else {
        return Vec::new();
    };
    let query = crate::input::text_of(content);
    if query.trim().is_empty() {
        return Vec::new();
    }
    let Some(provider) = inner.deps().providers.get(&provider_name).cloned() else {
        state.recall.off = true;
        inner.warn(format!(
            "semantic recall is off: no provider named {provider_name} in config.toml"
        ));
        return Vec::new();
    };
    let result = async {
        if state.recall.corpus.is_none() {
            state.recall.corpus = Some(build_corpus(inner, provider.as_ref(), &model).await?);
        }
        let query = provider
            .embed(&model, &[query])
            .await
            .map_err(|e| e.to_string())?
            .pop()
            .ok_or_else(|| "no embedding for the message".to_owned())?;
        Ok::<_, String>(query)
    }
    .await;
    let query = match result {
        Ok(q) => q,
        Err(e) => {
            state.recall.off = true;
            inner.warn(format!("semantic recall is off for this session: {e}"));
            return Vec::new();
        }
    };
    let config = &inner.deps().config.memory;
    let min = f32::from(config.recall_min_similarity.min(100)) / 100.0;
    let top = usize::try_from(config.recall_top_k).unwrap_or(usize::MAX);
    let Some(corpus) = &state.recall.corpus else {
        return Vec::new();
    };
    let mut scored: Vec<(f32, &Chunk)> = corpus
        .iter()
        .filter(|c| !state.recall.shown.contains(&c.digest))
        .map(|c| (cosine(&query, &c.vector), c))
        .filter(|(score, _)| *score >= min)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(top);
    let mut out = Vec::new();
    let mut shown = Vec::new();
    for (score, chunk) in scored {
        shown.push(chunk.digest.clone());
        out.push(format!(
            "<recalled-memory source=\"{}\" similarity=\"{:.2}\">\n{}\n</recalled-memory>",
            chunk.source.display(),
            score,
            chunk.text.trim_end()
        ));
    }
    state.recall.shown.extend(shown);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_and_lines() {
        assert_eq!(
            slug("User prefers tabs!").as_deref(),
            Some("user-prefers-tabs")
        );
        assert_eq!(slug("  ../../etc/passwd ").as_deref(), Some("etc-passwd"));
        assert_eq!(slug("!!!"), None);
        assert_eq!(slug(&"a".repeat(100)).map(|s| s.len()), Some(60));
        assert_eq!(one_line("a\nb\r\n\tc  "), "a b c");
    }

    #[test]
    fn headers_parse() {
        assert_eq!(
            header_of("---\nname: Tabs\ndescription: use tabs\n---\n\nbody"),
            Some(("Tabs".into(), "use tabs".into()))
        );
        assert_eq!(header_of("no header"), None);
        assert_eq!(header_of("---\ndescription: x\n---\n"), None);
    }

    #[test]
    fn cosine_and_chunks() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert!(cosine(&[1.0], &[1.0, 2.0]).abs() < 1e-6);
        assert!(cosine(&[0.0, 0.0], &[1.0, 2.0]).abs() < 1e-6);
        assert_eq!(chunks("a\n\n\n\nb"), vec!["a\n\nb"]);
        let long = "x".repeat(CHUNK_CHARS * 2 + 10);
        let parts = chunks(&format!("short\n\n{long}"));
        assert!(
            parts.iter().all(|p| p.chars().count() <= CHUNK_CHARS),
            "{parts:?}"
        );
        assert_eq!(
            parts.iter().map(|p| p.matches('x').count()).sum::<usize>(),
            long.len()
        );
        assert_eq!(chunks("  \n\n "), Vec::<String>::new());
    }

    #[test]
    fn the_tool_saves_views_lists_and_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let home = ManthanHome::new(dir.path().join("home"));
        let tool = MemoryTool { home: home.clone() };
        let mem = dir.path().join("home/projects/p/memory");
        let run = |v: serde_json::Value| {
            let input: MemoryInput = serde_json::from_value(v).unwrap();
            tool.run_sync(input, &mem).unwrap()
        };
        assert_eq!(
            run(serde_json::json!({"action": "list"})).content,
            "The memory is empty."
        );
        let saved = run(
            serde_json::json!({"action": "save", "name": "Tabs", "description": "use\ntabs", "content": "The user wants tabs."}),
        );
        assert!(!saved.is_error, "{saved:?}");
        let index = std::fs::read_to_string(mem.join(INDEX_FILE)).unwrap();
        assert!(index.contains("- [Tabs](tabs.md): use tabs"), "{index}");
        let updated = run(
            serde_json::json!({"action": "save", "name": "tabs", "description": "tabs", "content": "x"}),
        );
        assert!(updated.content.starts_with("Updated"));
        assert!(
            run(serde_json::json!({"action": "view", "name": "Tabs"}))
                .content
                .contains("\nx\n")
        );
        assert!(run(serde_json::json!({"action": "view", "name": "none"})).is_error);
        for bad in [
            serde_json::json!({"action": "save", "name": "", "description": "d", "content": "c"}),
            serde_json::json!({"action": "save", "name": "n", "content": "c"}),
            serde_json::json!({"action": "save", "name": "n", "description": "d"}),
            serde_json::json!({"action": "save", "name": "n", "description": "d", "content": "c".repeat(MAX_CONTENT_BYTES + 1)}),
            serde_json::json!({"action": "save", "name": "?!", "description": "d", "content": "c"}),
        ] {
            assert!(run(bad.clone()).is_error, "{bad}");
        }
        assert!(!run(serde_json::json!({"action": "delete", "name": "Tabs"})).is_error);
        assert!(run(serde_json::json!({"action": "delete", "name": "Tabs"})).is_error);
        assert!(
            !std::fs::read_to_string(mem.join(INDEX_FILE))
                .unwrap()
                .contains("Tabs")
        );
        assert!(parse(&serde_json::json!({"action": "fly"})).is_err());
        assert!(parse(&serde_json::json!({"action": "list", "extra": 1})).is_err());
    }
}
