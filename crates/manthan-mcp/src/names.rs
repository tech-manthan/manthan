//! Agent tool names for MCP tools: `mcp__<server>__<tool>`.
//!
//! Server names are `[A-Za-z0-9_-]+` (checked when the config loads) and may not contain `__`,
//! so the split is unambiguous. A tool name with characters providers refuse is cleaned to
//! `[A-Za-z0-9_-]` and the whole name is cut to 64 characters with a short hash suffix when
//! longer.

/// The agent tool name of `tool` on `server`.
#[must_use]
pub fn tool_name(server: &str, tool: &str) -> String {
    let clean: String = tool
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let full = format!("mcp__{server}__{clean}");
    if full.len() <= 64 {
        return full;
    }
    let hash = full.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{}_{:08x}", &full[..55], hash & 0xffff_ffff)
}

/// Splits an agent tool name into `(server, tool)`; `None` if it is not an MCP tool name.
/// The tool part is the cleaned name: look the original up in the server's tool list.
#[must_use]
pub fn parse_tool_name(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("mcp__")?;
    let (server, tool) = rest.split_once("__")?;
    (!server.is_empty() && !tool.is_empty()).then_some((server, tool))
}

/// `true` when `name` is a valid server name.
#[must_use]
pub fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("__")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_stay_short() {
        assert_eq!(
            tool_name("github", "create_issue"),
            "mcp__github__create_issue"
        );
        assert_eq!(
            parse_tool_name("mcp__github__create_issue"),
            Some(("github", "create_issue"))
        );
        assert_eq!(tool_name("s", "a.b/c"), "mcp__s__a_b_c");
        let long = tool_name("server", &"x".repeat(100));
        assert_eq!(long.len(), 64);
        assert!(parse_tool_name("bash").is_none());
        assert!(parse_tool_name("mcp____x").is_none());
        assert!(valid_server_name("my-server_2"));
        assert!(!valid_server_name("a__b"));
        assert!(!valid_server_name("a b"));
    }
}
