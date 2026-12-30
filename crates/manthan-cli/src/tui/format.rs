//! Short texts for tool calls, edit diffs and token counts (shared by the TUI and `exec`).

use manthan_agent_protocol::ContextUsage;
use serde_json::Value;

/// Longest summary, in characters.
const SUMMARY_MAX: usize = 160;

fn field<'a>(input: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|n| input.get(*n).and_then(Value::as_str))
}

fn clip(text: &str, max: usize) -> String {
    let one_line = text.lines().next().unwrap_or_default();
    let mut out: String = one_line.chars().take(max).collect();
    if one_line.chars().count() > max || text.lines().count() > 1 {
        out.push('…');
    }
    out
}

/// One line saying what a tool call does, e.g. `bash: cargo test` or `edit src/main.rs`.
pub fn tool_summary(tool: &str, input: &Value) -> String {
    let detail = match tool {
        "bash" => field(input, &["command"]).map(|c| format!("$ {c}")),
        "read" | "write" | "edit" => field(input, &["path", "file_path"]).map(str::to_owned),
        "glob" | "grep" => field(input, &["pattern"]).map(|p| match field(input, &["path"]) {
            Some(path) => format!("{p} in {path}"),
            None => p.to_owned(),
        }),
        "web_fetch" => field(input, &["url"]).map(str::to_owned),
        "todo" => Some("plan updated".to_owned()),
        "ask_user" => field(input, &["question"]).map(|q| format!("\"{q}\"")),
        _ => None,
    }
    .unwrap_or_else(|| {
        let text = input.to_string();
        if text == "{}" || text == "null" {
            String::new()
        } else {
            text
        }
    });
    let text = if detail.is_empty() {
        tool.to_owned()
    } else {
        format!("{tool} {detail}")
    };
    clip(&text, SUMMARY_MAX)
}

/// A unified diff for an `edit` or `write` call, from its input (`edit`: old → new string;
/// `write`: the new content). `None` for other tools.
pub fn call_diff(tool: &str, input: &Value) -> Option<String> {
    match tool {
        "edit" => {
            let old = field(input, &["old_string"])?;
            let new = field(input, &["new_string"])?;
            let old = with_newline(old);
            let new = with_newline(new);
            let diff = similar::TextDiff::from_lines(old.as_str(), new.as_str());
            Some(
                diff.unified_diff()
                    .context_radius(2)
                    .header("before", "after")
                    .to_string(),
            )
        }
        "write" => {
            let content = field(input, &["content"])?;
            let mut out = String::new();
            for line in content.lines() {
                out.push('+');
                out.push_str(line);
                out.push('\n');
            }
            Some(out)
        }
        _ => None,
    }
}

fn with_newline(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    }
}

/// `1234` → `1.2k`, `2500000` → `2.5M`.
pub fn tokens(n: u64) -> String {
    #[allow(clippy::cast_precision_loss)] // display only
    let f = n as f64;
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", f / 1_000.0)
    } else {
        format!("{:.1}M", f / 1_000_000.0)
    }
}

/// The token meter: `ctx 38% 12.3k/32.0k` (`~` before the numbers when estimated).
pub fn meter(context: &ContextUsage) -> String {
    let percent = context
        .used_tokens
        .saturating_mul(100)
        .checked_div(context.limit_tokens)
        .unwrap_or(0);
    format!(
        "ctx {percent}% {}{}/{}",
        if context.exact { "" } else { "~" },
        tokens(context.used_tokens),
        tokens(context.limit_tokens)
    )
}

/// The fill of the context window, 0–100.
pub fn percent(context: &ContextUsage) -> u64 {
    context
        .used_tokens
        .saturating_mul(100)
        .checked_div(context.limit_tokens)
        .unwrap_or(0)
        .min(100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summaries_per_tool() {
        for (tool, input, want) in [
            (
                "bash",
                json!({"command": "cargo test"}),
                "bash $ cargo test",
            ),
            ("read", json!({"path": "src/a.rs"}), "read src/a.rs"),
            (
                "edit",
                json!({"path": "b.rs", "old_string": "x"}),
                "edit b.rs",
            ),
            (
                "grep",
                json!({"pattern": "fn main", "path": "src"}),
                "grep fn main in src",
            ),
            (
                "web_fetch",
                json!({"url": "https://example.org"}),
                "web_fetch https://example.org",
            ),
            ("todo", json!({"todos": []}), "todo plan updated"),
            ("custom", json!({}), "custom"),
            ("bash", json!({"command": "a\nb"}), "bash $ a…"),
        ] {
            assert_eq!(tool_summary(tool, &input), want);
        }
    }

    #[test]
    fn edit_and_write_diffs() {
        let diff = call_diff(
            "edit",
            &json!({"path": "a", "old_string": "hello world", "new_string": "hello manthan"}),
        )
        .unwrap();
        assert!(diff.contains("-hello world"), "{diff}");
        assert!(diff.contains("+hello manthan"), "{diff}");
        let write = call_diff("write", &json!({"path": "a", "content": "one\ntwo"})).unwrap();
        assert_eq!(write, "+one\n+two\n");
        assert_eq!(call_diff("read", &json!({})), None);
    }

    #[test]
    fn token_meter() {
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(12_345), "12.3k");
        assert_eq!(tokens(2_500_000), "2.5M");
        let ctx = ContextUsage {
            used_tokens: 12_300,
            limit_tokens: 32_000,
            exact: false,
        };
        assert_eq!(meter(&ctx), "ctx 38% ~12.3k/32.0k");
        assert_eq!(percent(&ctx), 38);
        let zero = ContextUsage {
            used_tokens: 5,
            limit_tokens: 0,
            exact: true,
        };
        assert_eq!(meter(&zero), "ctx 0% 5/0");
    }
}
