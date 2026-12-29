//! `${VAR}` and `${VAR:-default}` in server configs, filled from the environment when a server
//! connects, so secrets stay out of the files.

use std::collections::BTreeMap;

use crate::{McpError, McpServerConfig, ScopedServer};

/// Fills `${VAR}` and `${VAR:-default}` in `text`. A variable that is not set and has no
/// default is an error naming it; `$` not followed by `{` is kept as it is.
pub fn expand(text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            return Err(format!("unclosed \"${{\" in {text:?}"));
        };
        let inner = &after[..end];
        let (name, default) = match inner.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (inner, None),
        };
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("invalid variable name {name:?} in {text:?}"));
        }
        match (lookup(name).filter(|v| !v.is_empty()), default) {
            (Some(value), _) => out.push_str(&value),
            (None, Some(default)) => out.push_str(default),
            (None, None) => {
                return Err(format!("the environment variable {name} is not set"));
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The process environment, for [`ScopedServer::resolve`].
#[must_use]
pub fn env_lookup(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

impl ScopedServer {
    /// The config with every `${VAR}` filled in. Fails naming the server and the variable.
    pub fn resolve(
        &self,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Result<McpServerConfig, McpError> {
        let fail = |e: String| McpError::Config(format!("server {}: {e}", self.name));
        let one = |s: &str| expand(s, lookup).map_err(fail);
        let map = |m: &BTreeMap<String, String>| -> Result<BTreeMap<String, String>, McpError> {
            m.iter().map(|(k, v)| Ok((k.clone(), one(v)?))).collect()
        };
        Ok(match &self.config {
            McpServerConfig::Stdio {
                command,
                args,
                env,
                cwd,
            } => McpServerConfig::Stdio {
                command: one(command)?,
                args: args.iter().map(|a| one(a)).collect::<Result<_, _>>()?,
                env: map(env)?,
                cwd: match cwd {
                    Some(c) => Some(one(&c.to_string_lossy())?.into()),
                    None => None,
                },
            },
            McpServerConfig::Http {
                url,
                headers,
                oauth,
            } => McpServerConfig::Http {
                url: one(url)?,
                headers: map(headers)?,
                oauth: oauth.clone(),
            },
            McpServerConfig::Sse { url, headers } => McpServerConfig::Sse {
                url: one(url)?,
                headers: map(headers)?,
            },
        })
    }
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly
mod tests {
    use super::*;
    use crate::McpScope;

    fn env(name: &str) -> Option<String> {
        match name {
            "TOKEN" => Some("s3cret".to_owned()),
            "EMPTY" => Some(String::new()),
            _ => None,
        }
    }

    #[test]
    fn variables_and_defaults_are_filled() {
        assert_eq!(expand("Bearer ${TOKEN}", &env).unwrap(), "Bearer s3cret");
        assert_eq!(expand("${MISSING:-x}/${TOKEN}", &env).unwrap(), "x/s3cret");
        assert_eq!(expand("${EMPTY:-fallback}", &env).unwrap(), "fallback");
        assert_eq!(expand("${MISSING:-}", &env).unwrap(), "");
        assert_eq!(
            expand("cost $5 and $HOME", &env).unwrap(),
            "cost $5 and $HOME"
        );
        assert_eq!(expand("no vars", &env).unwrap(), "no vars");
    }

    #[test]
    fn errors_name_the_problem() {
        assert_eq!(
            expand("${MISSING}", &env).unwrap_err(),
            "the environment variable MISSING is not set"
        );
        assert!(expand("${TOKEN", &env).unwrap_err().contains("unclosed"));
        assert!(
            expand("${A-B}", &env)
                .unwrap_err()
                .contains("invalid variable")
        );
        assert!(
            expand("${}", &env)
                .unwrap_err()
                .contains("invalid variable")
        );
    }

    #[test]
    fn every_string_of_a_server_is_expanded() {
        let server = ScopedServer {
            name: "fs".to_owned(),
            scope: McpScope::User,
            config: McpServerConfig::Stdio {
                command: "${MISSING:-mcp-fs}".to_owned(),
                args: vec!["--token=${TOKEN}".to_owned()],
                env: BTreeMap::from([("T".to_owned(), "${TOKEN}".to_owned())]),
                cwd: Some("${MISSING:-/tmp}".into()),
            },
        };
        let McpServerConfig::Stdio {
            command,
            args,
            env: vars,
            cwd,
        } = server.resolve(&env).unwrap()
        else {
            panic!("stdio expected");
        };
        assert_eq!(command, "mcp-fs");
        assert_eq!(args, ["--token=s3cret"]);
        assert_eq!(vars["T"], "s3cret");
        assert_eq!(cwd.unwrap(), std::path::PathBuf::from("/tmp"));

        let http = ScopedServer {
            name: "tracker".to_owned(),
            scope: McpScope::Project,
            config: McpServerConfig::Http {
                url: "https://${HOST}/mcp".to_owned(),
                headers: BTreeMap::new(),
                oauth: None,
            },
        };
        let err = http.resolve(&env).unwrap_err().to_string();
        assert!(
            err.contains("server tracker") && err.contains("HOST"),
            "{err}"
        );
    }
}
