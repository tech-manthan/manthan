//! Translations between ACP values and the agent's: prompt content, MCP servers, tool calls,
//! modes and config options, stored items for replay, and times.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use manthan_agent_protocol::{
    ImageSource, Item, ItemKind, ModelRef, PermissionMode, ThinkingLevel, TodoItem, TodoStatus,
    ToolCall as CoreToolCall, ToolResult, UnixMillis, UserContent, UserInput,
};
use manthan_mcp::{McpScope, McpServerConfig, ScopedServer};
use serde_json::{Value, json};

use crate::wire::{
    ContentBlock, ContentChunk, EmbeddedResource, McpServer, Plan, PlanEntry, SessionConfigOption,
    SessionConfigSelectOption, SessionMode, SessionModeState, SessionUpdate, ToolCall,
    ToolCallContent, ToolCallLocation, ToolCallStatus, ToolKind,
};

/// Config option ids.
pub const MODE_OPTION: &str = "mode";
/// The model option.
pub const MODEL_OPTION: &str = "model";
/// The thinking-level option.
pub const THOUGHT_OPTION: &str = "thought_level";
/// The thinking-level value meaning "as configured".
pub const THOUGHT_DEFAULT: &str = "default";

/// The most tool output a tool call shows while it runs.
pub const MAX_LIVE_OUTPUT: usize = 64 * 1024;

/// The message a prompt's content becomes.
#[must_use]
pub fn user_input(prompt: &[ContentBlock], cwd: &Path) -> UserInput {
    let mut content = Vec::new();
    for block in prompt {
        match block {
            ContentBlock::Text { text } => content.push(UserContent::Text { text: text.clone() }),
            ContentBlock::Image {
                data,
                mime_type,
                uri,
            } => {
                if data.is_empty()
                    && let Some(url) = uri.as_deref().filter(|u| u.starts_with("https://"))
                {
                    content.push(UserContent::Image {
                        source: ImageSource::Url {
                            url: url.to_owned(),
                        },
                    });
                } else {
                    content.push(UserContent::Image {
                        source: ImageSource::Base64 {
                            media_type: mime_type.clone(),
                            data: data.clone(),
                        },
                    });
                }
            }
            ContentBlock::Audio { mime_type, .. } => content.push(UserContent::Text {
                text: format!(
                    "[an audio attachment ({mime_type}) was left out: audio is not supported]"
                ),
            }),
            ContentBlock::ResourceLink { uri, name, .. } => match file_path(uri, cwd) {
                Some(path) => content.push(UserContent::Mention { path }),
                None => content.push(UserContent::Text {
                    text: format!("[{name}]({uri})"),
                }),
            },
            ContentBlock::Resource { resource } => match resource {
                EmbeddedResource::Text { uri, text, .. } => {
                    let fence = fence_for(text);
                    content.push(UserContent::Text {
                        text: format!("{uri}\n{fence}\n{text}\n{fence}"),
                    });
                }
                EmbeddedResource::Blob {
                    uri,
                    blob,
                    mime_type,
                } => match mime_type.as_deref() {
                    Some(m) if m.starts_with("image/") => content.push(UserContent::Image {
                        source: ImageSource::Base64 {
                            media_type: m.to_owned(),
                            data: blob.clone(),
                        },
                    }),
                    _ => content.push(UserContent::Text {
                        text: format!("[the binary attachment {uri} was left out]"),
                    }),
                },
            },
        }
    }
    UserInput { content }
}

/// A fence longer than any run of backticks in `text`.
fn fence_for(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

/// The path of a `file://` URI (or a plain path), against `cwd` when relative.
#[must_use]
pub fn file_path(uri: &str, cwd: &Path) -> Option<PathBuf> {
    let raw = if let Some(rest) = uri.strip_prefix("file://") {
        // `file:///abs/path` or `file://localhost/abs/path`.
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        percent_decode(rest)?
    } else if uri.contains("://") || uri.starts_with("mailto:") || uri.starts_with("data:") {
        return None;
    } else {
        uri.to_owned()
    };
    let path = PathBuf::from(raw);
    Some(if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    })
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The client's MCP servers as Manthan servers of scope `local`. Fails with the field at fault.
///
/// # Errors
/// An `acp` server, an unknown transport, or a missing command or URL.
pub fn mcp_servers(servers: &[McpServer]) -> Result<Vec<ScopedServer>, (String, String)> {
    servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let at = |field: &str| format!("mcpServers[{i}].{field}");
            if s.name.trim().is_empty() {
                return Err((at("name"), "an MCP server needs a name".to_owned()));
            }
            let pairs =
                |list: &[(String, String)]| list.iter().cloned().collect::<BTreeMap<_, _>>();
            let config = match s.kind.as_deref() {
                None | Some("stdio") => {
                    let command = s.command.clone().ok_or_else(|| {
                        (at("command"), "a stdio server needs `command`".to_owned())
                    })?;
                    McpServerConfig::Stdio {
                        command: command.to_string_lossy().into_owned(),
                        args: s.args.clone(),
                        env: pairs(
                            &s.env
                                .iter()
                                .map(|e| (e.name.clone(), e.value.clone()))
                                .collect::<Vec<_>>(),
                        ),
                        cwd: None,
                    }
                }
                Some(kind @ ("http" | "sse")) => {
                    let url = s
                        .url
                        .clone()
                        .ok_or_else(|| (at("url"), format!("an {kind} server needs `url`")))?;
                    let headers = pairs(
                        &s.headers
                            .iter()
                            .map(|h| (h.name.clone(), h.value.clone()))
                            .collect::<Vec<_>>(),
                    );
                    if kind == "http" {
                        McpServerConfig::Http {
                            url,
                            headers,
                            oauth: None,
                        }
                    } else {
                        McpServerConfig::Sse { url, headers }
                    }
                }
                Some("acp") => {
                    return Err((
                        at("type"),
                        "MCP over ACP is not supported (it is unstable in the protocol)".to_owned(),
                    ));
                }
                Some(other) => {
                    return Err((at("type"), format!("unknown MCP transport {other:?}")));
                }
            };
            Ok(ScopedServer {
                name: s.name.clone(),
                scope: McpScope::Local,
                config,
            })
        })
        .collect()
}

/// The ACP kind of a tool.
#[must_use]
pub fn tool_kind(tool: &str) -> ToolKind {
    match tool {
        "read" => ToolKind::Read,
        "glob" | "grep" => ToolKind::Search,
        "write" | "edit" | "notebook_edit" => ToolKind::Edit,
        "bash" => ToolKind::Execute,
        "web_fetch" | "web_search" => ToolKind::Fetch,
        "todo" => ToolKind::Think,
        _ => ToolKind::Other,
    }
}

fn str_field<'a>(input: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|n| input.get(*n).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
}

fn short(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    if line.chars().count() > 80 {
        let cut: String = line.chars().take(77).collect();
        format!("{cut}...")
    } else if line.len() < text.trim_end().len() {
        format!("{line} ...")
    } else {
        line.to_owned()
    }
}

/// A short title for a tool call.
#[must_use]
pub fn tool_title(tool: &str, input: &Value) -> String {
    let path = str_field(input, &["path", "file_path", "notebook_path"]);
    match (tool, path) {
        ("read", Some(p)) => format!("Read {p}"),
        ("write", Some(p)) => format!("Write {p}"),
        ("edit" | "notebook_edit", Some(p)) => format!("Edit {p}"),
        ("bash", _) => str_field(input, &["command"]).map_or_else(
            || "Run a command".to_owned(),
            |c| format!("Run `{}`", short(c)),
        ),
        ("glob", _) => str_field(input, &["pattern"])
            .map_or_else(|| "Find files".to_owned(), |p| format!("Find `{p}`")),
        ("grep", _) => str_field(input, &["pattern"])
            .map_or_else(|| "Search".to_owned(), |p| format!("Search `{}`", short(p))),
        ("web_fetch", _) => {
            str_field(input, &["url"]).map_or_else(|| "Fetch".to_owned(), |u| format!("Fetch {u}"))
        }
        ("web_search", _) => str_field(input, &["query"]).map_or_else(
            || "Search the web".to_owned(),
            |q| format!("Search the web: {}", short(q)),
        ),
        ("todo", _) => "Update the plan".to_owned(),
        _ => match tool.strip_prefix("mcp__").and_then(|r| r.split_once("__")) {
            Some((server, name)) => format!("{server}: {name}"),
            None => tool.to_owned(),
        },
    }
}

fn absolute(path: &str, cwd: &Path) -> PathBuf {
    let p = PathBuf::from(path);
    if p.is_absolute() { p } else { cwd.join(p) }
}

/// The files a tool call touches.
#[must_use]
pub fn tool_locations(tool: &str, input: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
    let Some(path) = str_field(input, &["path", "file_path", "notebook_path"]) else {
        return Vec::new();
    };
    if !matches!(
        tool,
        "read" | "write" | "edit" | "notebook_edit" | "glob" | "grep"
    ) {
        return Vec::new();
    }
    let line = (tool == "read")
        .then(|| input.get("offset").and_then(Value::as_u64))
        .flatten()
        .and_then(|l| u32::try_from(l).ok());
    vec![ToolCallLocation {
        path: absolute(path, cwd),
        line,
    }]
}

/// The diff a `write` or `edit` call will make, if it is one. `write` reads the file as it is
/// now (files over 1 MiB, or not text, show no old text).
#[must_use]
pub fn tool_diff(tool: &str, input: &Value, cwd: &Path) -> Option<ToolCallContent> {
    let path = absolute(str_field(input, &["path", "file_path"])?, cwd);
    match tool {
        "write" => {
            let new_text = input.get("content")?.as_str()?.to_owned();
            let old_text = std::fs::metadata(&path)
                .ok()
                .filter(|m| m.is_file() && m.len() <= 1024 * 1024)
                .and_then(|_| std::fs::read_to_string(&path).ok());
            Some(ToolCallContent::Diff {
                path,
                old_text,
                new_text,
            })
        }
        "edit" => Some(ToolCallContent::Diff {
            path,
            old_text: Some(input.get("old_string")?.as_str()?.to_owned()),
            new_text: input.get("new_string")?.as_str()?.to_owned(),
        }),
        _ => None,
    }
}

/// Text as tool call content.
#[must_use]
pub fn text_content(text: impl Into<String>) -> ToolCallContent {
    ToolCallContent::Content {
        content: ContentBlock::text(text),
    }
}

/// The end of `text`, at most `max` bytes, cut at a character boundary.
#[must_use]
pub fn tail(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// A tool call as the client first sees it, with everything known from its input.
#[must_use]
pub fn tool_call(call: &CoreToolCall, cwd: &Path, status: ToolCallStatus) -> ToolCall {
    let has_input = !call.input.is_null();
    ToolCall {
        tool_call_id: call.call_id.0.clone(),
        title: tool_title(&call.tool, &call.input),
        kind: tool_kind(&call.tool),
        status,
        content: if has_input {
            tool_diff(&call.tool, &call.input, cwd)
                .into_iter()
                .collect()
        } else {
            Vec::new()
        },
        locations: tool_locations(&call.tool, &call.input, cwd),
        raw_input: has_input.then(|| call.input.clone()),
        raw_output: None,
    }
}

/// The status, content and raw output of a finished call.
#[must_use]
pub fn result_parts(
    tool: &str,
    result: &ToolResult,
    diff: Option<ToolCallContent>,
) -> (ToolCallStatus, Vec<ToolCallContent>, Value) {
    let failed = result.output.is_error;
    let status = if failed {
        ToolCallStatus::Failed
    } else {
        ToolCallStatus::Completed
    };
    let mut content = Vec::new();
    match diff {
        Some(d) if !failed && tool_kind(tool) == ToolKind::Edit => content.push(d),
        _ => {
            if !result.output.content.is_empty() {
                content.push(text_content(tail(&result.output.content, MAX_LIVE_OUTPUT)));
            }
        }
    }
    let raw = json!({ "content": result.output.content, "is_error": failed });
    (status, content, raw)
}

/// The id and display name of a mode.
#[must_use]
pub fn mode_info(mode: PermissionMode) -> SessionMode {
    let (name, description) = match mode {
        PermissionMode::Default => ("Ask", "Reads run; edits, commands and network ask first"),
        PermissionMode::AcceptEdits => (
            "Accept edits",
            "Edits inside the project run; commands and network ask",
        ),
        PermissionMode::Plan => ("Plan", "Read-only: research and propose a plan"),
        PermissionMode::Auto => (
            "Auto (sandboxed)",
            "Edits and commands run inside the OS sandbox; risky ones still ask",
        ),
        PermissionMode::Bypass => ("Bypass", "Never ask"),
    };
    SessionMode {
        id: mode.as_str().to_owned(),
        name: name.to_owned(),
        description: Some(description.to_owned()),
    }
}

/// A mode from its id.
#[must_use]
pub fn parse_mode(id: &str) -> Option<PermissionMode> {
    PermissionMode::ALL.into_iter().find(|m| m.as_str() == id)
}

/// `provider/model`.
#[must_use]
pub fn model_id(model: &ModelRef) -> String {
    format!("{}/{}", model.provider, model.model)
}

/// What a session's config options show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Current mode.
    pub mode: PermissionMode,
    /// The modes that may be chosen.
    pub modes: Vec<PermissionMode>,
    /// Current model.
    pub model: ModelRef,
    /// The models that may be chosen.
    pub models: Vec<ModelRef>,
    /// Thinking level (`None`: as configured).
    pub thinking: Option<ThinkingLevel>,
}

impl Settings {
    /// The modes, the current one included even when it is not selectable.
    fn modes(&self) -> Vec<PermissionMode> {
        let mut modes = self.modes.clone();
        if !modes.contains(&self.mode) {
            modes.push(self.mode);
        }
        modes
    }

    /// The models, the current one first when it is not in the list.
    #[must_use]
    pub fn models(&self) -> Vec<ModelRef> {
        let mut models = self.models.clone();
        if !models.contains(&self.model) {
            models.insert(0, self.model.clone());
        }
        models
    }

    /// `modes` of the session answers.
    #[must_use]
    pub fn mode_state(&self) -> SessionModeState {
        SessionModeState {
            current_mode_id: self.mode.as_str().to_owned(),
            available_modes: self.modes().into_iter().map(mode_info).collect(),
        }
    }

    /// Every config option with its current value.
    #[must_use]
    pub fn config_options(&self) -> Vec<SessionConfigOption> {
        let mode = SessionConfigOption {
            id: MODE_OPTION.to_owned(),
            name: "Mode".to_owned(),
            description: Some("How much the agent may do without asking".to_owned()),
            category: Some("mode".to_owned()),
            kind: "select".to_owned(),
            current_value: self.mode.as_str().to_owned(),
            options: self
                .modes()
                .into_iter()
                .map(|m| {
                    let info = mode_info(m);
                    SessionConfigSelectOption {
                        value: info.id,
                        name: info.name,
                        description: info.description,
                    }
                })
                .collect(),
        };
        let model = SessionConfigOption {
            id: MODEL_OPTION.to_owned(),
            name: "Model".to_owned(),
            description: None,
            category: Some("model".to_owned()),
            kind: "select".to_owned(),
            current_value: model_id(&self.model),
            options: self
                .models()
                .iter()
                .map(|m| SessionConfigSelectOption {
                    value: model_id(m),
                    name: m.model.clone(),
                    description: Some(format!("from provider {}", m.provider)),
                })
                .collect(),
        };
        let levels = [
            (THOUGHT_DEFAULT, "As configured"),
            ("low", "Low"),
            ("medium", "Medium"),
            ("high", "High"),
        ];
        let thought = SessionConfigOption {
            id: THOUGHT_OPTION.to_owned(),
            name: "Thinking".to_owned(),
            description: Some("How much a model that can think does so first".to_owned()),
            category: Some("thought_level".to_owned()),
            kind: "select".to_owned(),
            current_value: thinking_id(self.thinking).to_owned(),
            options: levels
                .iter()
                .map(|(value, name)| SessionConfigSelectOption {
                    value: (*value).to_owned(),
                    name: (*name).to_owned(),
                    description: None,
                })
                .collect(),
        };
        vec![mode, model, thought]
    }
}

/// The value id of a thinking level.
#[must_use]
pub const fn thinking_id(level: Option<ThinkingLevel>) -> &'static str {
    match level {
        None => THOUGHT_DEFAULT,
        Some(ThinkingLevel::Low) => "low",
        Some(ThinkingLevel::Medium) => "medium",
        Some(ThinkingLevel::High) => "high",
    }
}

/// A thinking level from its value id (`Some(None)`: as configured).
#[must_use]
pub fn parse_thinking(id: &str) -> Option<Option<ThinkingLevel>> {
    match id {
        THOUGHT_DEFAULT => Some(None),
        "low" => Some(Some(ThinkingLevel::Low)),
        "medium" => Some(Some(ThinkingLevel::Medium)),
        "high" => Some(Some(ThinkingLevel::High)),
        _ => None,
    }
}

/// The plan update for a todo list.
#[must_use]
pub fn plan(todos: &[TodoItem]) -> SessionUpdate {
    SessionUpdate::Plan(Plan {
        entries: todos
            .iter()
            .map(|t| PlanEntry {
                content: t.content.clone(),
                priority: "medium".to_owned(),
                status: match t.status {
                    TodoStatus::Pending => "pending",
                    TodoStatus::InProgress => "in_progress",
                    TodoStatus::Completed => "completed",
                }
                .to_owned(),
            })
            .collect(),
    })
}

/// The updates that replay stored items (`session/load`).
#[must_use]
pub fn replay(items: &[Item], cwd: &Path) -> Vec<SessionUpdate> {
    let results: BTreeMap<&str, &ToolResult> = items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::ToolResult(r) => Some((r.call_id.0.as_str(), r)),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for item in items {
        let id = Some(item.id.to_string());
        match &item.kind {
            ItemKind::UserMessage { content } => {
                for part in content {
                    let block = match part {
                        UserContent::Text { text } => ContentBlock::text(text.clone()),
                        UserContent::Mention { path } => {
                            let path = if path.is_absolute() {
                                path.clone()
                            } else {
                                cwd.join(path)
                            };
                            ContentBlock::ResourceLink {
                                uri: file_uri(&path),
                                name: path.file_name().map_or_else(
                                    || path.to_string_lossy().into_owned(),
                                    |n| n.to_string_lossy().into_owned(),
                                ),
                                mime_type: None,
                                title: None,
                            }
                        }
                        UserContent::Image {
                            source: ImageSource::Base64 { media_type, data },
                        } => ContentBlock::Image {
                            data: data.clone(),
                            mime_type: media_type.clone(),
                            uri: None,
                        },
                        UserContent::Image { .. } => ContentBlock::text("[image]"),
                        _ => continue,
                    };
                    out.push(SessionUpdate::UserMessageChunk(ContentChunk {
                        content: block,
                        message_id: id.clone(),
                    }));
                }
            }
            ItemKind::AssistantText { text } if !text.is_empty() => {
                out.push(SessionUpdate::AgentMessageChunk(ContentChunk {
                    content: ContentBlock::text(text.clone()),
                    message_id: id,
                }));
            }
            ItemKind::Reasoning { text, .. } if !text.is_empty() => {
                out.push(SessionUpdate::AgentThoughtChunk(ContentChunk {
                    content: ContentBlock::text(text.clone()),
                    message_id: id,
                }));
            }
            ItemKind::ToolCall(call) => {
                // The file has changed since: show the edit as the input says, no old text.
                let diff = tool_diff(&call.tool, &call.input, cwd).map(|d| match d {
                    ToolCallContent::Diff {
                        path,
                        new_text,
                        old_text,
                    } if call.tool == "write" => {
                        let _ = old_text;
                        ToolCallContent::Diff {
                            path,
                            old_text: None,
                            new_text,
                        }
                    }
                    other => other,
                });
                let mut shown = tool_call(call, cwd, ToolCallStatus::Failed);
                shown.content.clear();
                match results.get(call.call_id.0.as_str()) {
                    Some(result) => {
                        let (status, content, raw) = result_parts(&call.tool, result, diff);
                        shown.status = status;
                        shown.content = content;
                        shown.raw_output = Some(raw);
                    }
                    None => shown.content.extend(diff),
                }
                out.push(SessionUpdate::ToolCall(shown));
            }
            _ => {}
        }
    }
    out
}

/// A `file://` URI for an absolute path.
#[must_use]
pub fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A time as RFC 3339 in UTC (`2027-01-02T10:00:00.000Z`).
#[must_use]
pub fn rfc3339(at: UnixMillis) -> String {
    let millis = at.0.rem_euclid(1000);
    let secs = at.0.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{EnvVariable, HttpHeader};

    #[test]
    fn times_are_rfc3339() {
        assert_eq!(rfc3339(UnixMillis(0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            rfc3339(UnixMillis(1_798_891_200_123)),
            "2027-01-02T12:00:00.123Z"
        );
        assert_eq!(
            rfc3339(UnixMillis(951_782_400_000)),
            "2000-02-29T00:00:00.000Z"
        );
    }

    #[test]
    fn file_links_become_mentions() {
        let cwd = Path::new("/work");
        assert_eq!(
            file_path("file:///work/a%20b.rs", cwd),
            Some(PathBuf::from("/work/a b.rs"))
        );
        assert_eq!(
            file_path("src/x.rs", cwd),
            Some(PathBuf::from("/work/src/x.rs"))
        );
        assert_eq!(file_path("https://example.invalid/x", cwd), None);
        let input = user_input(
            &[
                ContentBlock::text("look"),
                ContentBlock::ResourceLink {
                    uri: "file:///work/x.rs".into(),
                    name: "x.rs".into(),
                    mime_type: None,
                    title: None,
                },
                ContentBlock::ResourceLink {
                    uri: "https://example.invalid/doc".into(),
                    name: "doc".into(),
                    mime_type: None,
                    title: None,
                },
            ],
            cwd,
        );
        assert_eq!(
            input.content,
            vec![
                UserContent::Text {
                    text: "look".into()
                },
                UserContent::Mention {
                    path: "/work/x.rs".into()
                },
                UserContent::Text {
                    text: "[doc](https://example.invalid/doc)".into()
                },
            ]
        );
        assert_eq!(file_uri(Path::new("/work/a b.rs")), "file:///work/a%20b.rs");
    }

    #[test]
    fn embedded_text_is_fenced_longer_than_its_backticks() {
        let input = user_input(
            &[ContentBlock::Resource {
                resource: EmbeddedResource::Text {
                    uri: "file:///a.md".into(),
                    text: "```rust\nfn x() {}\n```".into(),
                    mime_type: None,
                },
            }],
            Path::new("/"),
        );
        let UserContent::Text { text } = &input.content[0] else {
            panic!()
        };
        assert!(text.starts_with("file:///a.md\n````\n"), "{text}");
        assert!(text.ends_with("\n````"));
    }

    #[test]
    fn mcp_servers_translate_and_acp_is_refused() {
        let servers = mcp_servers(&[
            McpServer {
                kind: None,
                name: "fs".into(),
                command: Some("/bin/fs".into()),
                args: vec!["-v".into()],
                env: vec![EnvVariable {
                    name: "A".into(),
                    value: "1".into(),
                }],
                url: None,
                headers: vec![],
            },
            McpServer {
                kind: Some("http".into()),
                name: "web".into(),
                command: None,
                args: vec![],
                env: vec![],
                url: Some("http://127.0.0.1:1/mcp".into()),
                headers: vec![HttpHeader {
                    name: "X".into(),
                    value: "y".into(),
                }],
            },
        ])
        .unwrap();
        assert_eq!(servers[0].scope, McpScope::Local);
        assert!(
            matches!(&servers[0].config, McpServerConfig::Stdio { command, env, .. }
            if command == "/bin/fs" && env.get("A").map(String::as_str) == Some("1"))
        );
        assert!(
            matches!(&servers[1].config, McpServerConfig::Http { headers, .. }
            if headers.get("X").map(String::as_str) == Some("y"))
        );
        let err = mcp_servers(&[McpServer {
            kind: Some("acp".into()),
            name: "x".into(),
            command: None,
            args: vec![],
            env: vec![],
            url: None,
            headers: vec![],
        }])
        .unwrap_err();
        assert_eq!(err.0, "mcpServers[0].type");
        let err = mcp_servers(&[McpServer {
            kind: None,
            name: "x".into(),
            command: None,
            args: vec![],
            env: vec![],
            url: None,
            headers: vec![],
        }])
        .unwrap_err();
        assert_eq!(err.0, "mcpServers[0].command");
    }

    #[test]
    fn tools_get_kinds_titles_and_locations() {
        let cwd = Path::new("/work");
        assert_eq!(tool_kind("grep"), ToolKind::Search);
        assert_eq!(tool_kind("mcp__fs__read"), ToolKind::Other);
        assert_eq!(
            tool_title("bash", &json!({"command": "cargo test\nmore"})),
            "Run `cargo test ...`"
        );
        assert_eq!(
            tool_title("mcp__fs__read_file", &json!({})),
            "fs: read_file"
        );
        assert_eq!(
            tool_locations("read", &json!({"path": "src/a.rs", "offset": 7}), cwd),
            vec![ToolCallLocation {
                path: "/work/src/a.rs".into(),
                line: Some(7)
            }]
        );
        assert_eq!(tool_locations("bash", &json!({"path": "x"}), cwd).len(), 0);
        assert_eq!(
            tool_diff(
                "edit",
                &json!({"path": "a.rs", "old_string": "a", "new_string": "b"}),
                cwd
            ),
            Some(ToolCallContent::Diff {
                path: "/work/a.rs".into(),
                old_text: Some("a".into()),
                new_text: "b".into()
            })
        );
    }

    #[test]
    fn config_options_offer_the_current_values() {
        let model = ModelRef {
            provider: "p".into(),
            model: "m".into(),
        };
        let s = Settings {
            mode: PermissionMode::Plan,
            modes: vec![PermissionMode::Default],
            model: model.clone(),
            models: vec![],
            thinking: Some(ThinkingLevel::High),
        };
        let options = s.config_options();
        assert_eq!(options[0].current_value, "plan");
        assert_eq!(options[0].options.len(), 2);
        assert_eq!(options[1].current_value, "p/m");
        assert_eq!(options[2].current_value, "high");
        assert_eq!(parse_thinking("default"), Some(None));
        assert_eq!(
            parse_mode("accept-edits"),
            Some(PermissionMode::AcceptEdits)
        );
        assert_eq!(s.mode_state().available_modes.len(), 2);
    }

    #[test]
    fn tails_cut_at_character_boundaries() {
        assert_eq!(tail("héllo", 4), "llo");
        assert_eq!(tail("abc", 10), "abc");
    }
}
