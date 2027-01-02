//! What a task adds to the agent's setup: its `[config]` table laid over the eval config, and
//! its `home/` files laid over the throwaway Manthan home, both with placeholders filled.
//!
//! | Placeholder | Value |
//! |---|---|
//! | `{{task_dir}}` | the task directory (fake servers, hook scripts, ...) |
//! | `{{tasks_dir}}` | the suite directory (shared fixtures such as `_fixtures/`) |
//! | `{{work}}` | the repo copy the agent works in |
//! | `{{home}}` | the throwaway Manthan home |
//! | `{{env:NAME}}` | the runner's environment variable `NAME` (an error when unset) |

use std::path::{Path, PathBuf};

use manthan_agent_core::AgentConfig;

/// Values for the placeholders of one task run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholders {
    /// `{{task_dir}}`.
    pub task_dir: PathBuf,
    /// `{{tasks_dir}}`.
    pub tasks_dir: PathBuf,
    /// `{{work}}`.
    pub work: PathBuf,
    /// `{{home}}`.
    pub home: PathBuf,
}

/// A path as a placeholder fills it in. On Windows with `/` separators and without the `\\?\`
/// prefix of resolved paths: the files filled in are JSON and TOML, where `\` starts an
/// escape, and Windows programs take `/` as well.
fn placeholder_path(path: &Path) -> String {
    let text = path.display().to_string();
    if !cfg!(windows) {
        return text;
    }
    let text = match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text,
    };
    text.replace('\\', "/")
}

impl Placeholders {
    /// `text` with every placeholder replaced; an unknown placeholder or an unset variable
    /// is an error naming it.
    pub fn fill(&self, text: &str) -> Result<String, String> {
        self.fill_with(text, &|name| std::env::var(name).ok())
    }

    fn fill_with(
        &self,
        text: &str,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<String, String> {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("{{") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find("}}") else {
                return Err(format!("unclosed placeholder in {text:?}"));
            };
            let name = after[..end].trim();
            let value = match name {
                "task_dir" => placeholder_path(&self.task_dir),
                "tasks_dir" => placeholder_path(&self.tasks_dir),
                "work" => placeholder_path(&self.work),
                "home" => placeholder_path(&self.home),
                _ => match name.strip_prefix("env:") {
                    Some(var) if !var.is_empty() => env(var).ok_or_else(|| {
                        format!("the task needs the environment variable {var}, which is not set")
                    })?,
                    _ => return Err(format!("unknown placeholder {{{{{name}}}}}")),
                },
            };
            out.push_str(&value);
            rest = &after[end + 2..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// A copy of `table` with placeholders filled in every string, at any depth.
    pub fn fill_table(&self, table: &toml::Table) -> Result<toml::Table, String> {
        let mut out = toml::Table::new();
        for (key, value) in table {
            out.insert(key.clone(), self.fill_value(value)?);
        }
        Ok(out)
    }

    fn fill_value(&self, value: &toml::Value) -> Result<toml::Value, String> {
        Ok(match value {
            toml::Value::String(s) => toml::Value::String(self.fill(s)?),
            toml::Value::Array(items) => toml::Value::Array(
                items
                    .iter()
                    .map(|v| self.fill_value(v))
                    .collect::<Result<_, _>>()?,
            ),
            toml::Value::Table(t) => toml::Value::Table(self.fill_table(t)?),
            other => other.clone(),
        })
    }
}

/// Lays `overlay` over `base`: tables merge key by key, anything else is replaced.
pub fn merge(base: &mut toml::Table, overlay: &toml::Table) {
    for (key, value) in overlay {
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

/// `config` with the task's `[config]` table laid over it. Keys the agent does not know are
/// an error, as in `config.toml`.
pub fn apply_config(config: &AgentConfig, overlay: &toml::Table) -> Result<AgentConfig, String> {
    let mut table = toml::Table::try_from(config).map_err(|e| format!("eval config: {e}"))?;
    merge(&mut table, overlay);
    toml::Value::Table(table)
        .try_into()
        .map_err(|e: toml::de::Error| format!("task [config]: {}", e.message()))
}

/// Copies the task's `home/` tree into the Manthan home, filling placeholders in text files
/// (files that are not UTF-8 are copied as they are). Executable bits are kept, so hook
/// scripts stay runnable.
pub fn copy_home(from: &Path, to: &Path, fill: &Placeholders) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut entries: Vec<_> = std::fs::read_dir(from)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| format!("{}: {e}", from.display()))?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let kind = entry
            .file_type()
            .map_err(|e| format!("{}: {e}", src.display()))?;
        if kind.is_symlink() {
            return Err(format!("{}: symlinks are not allowed", src.display()));
        }
        if kind.is_dir() {
            copy_home(&src, &dst, fill)?;
            continue;
        }
        let bytes = std::fs::read(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        let bytes = match String::from_utf8(bytes) {
            Ok(text) => fill
                .fill(&text)
                .map_err(|e| format!("{}: {e}", src.display()))?
                .into_bytes(),
            Err(e) => e.into_bytes(),
        };
        std::fs::write(&dst, bytes).map_err(|e| format!("{}: {e}", dst.display()))?;
        let mode = std::fs::metadata(&src)
            .map_err(|e| format!("{}: {e}", src.display()))?
            .permissions();
        std::fs::set_permissions(&dst, mode).map_err(|e| format!("{}: {e}", dst.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Placeholders {
        Placeholders {
            task_dir: "/suite/t".into(),
            tasks_dir: "/suite".into(),
            work: "/tmp/w".into(),
            home: "/tmp/h".into(),
        }
    }

    #[test]
    fn placeholders_fill_or_fail_by_name() {
        let env = |name: &str| (name == "SET_VAR").then(|| "value".to_owned());
        let p = places();
        let cases: &[(&str, Result<&str, &str>)] = &[
            ("plain", Ok("plain")),
            ("{{task_dir}}/fake.py", Ok("/suite/t/fake.py")),
            ("{{ tasks_dir }}/_fixtures", Ok("/suite/_fixtures")),
            ("{{work}}:{{home}}", Ok("/tmp/w:/tmp/h")),
            ("x={{env:SET_VAR}}", Ok("x=value")),
            ("{{env:UNSET_VAR}}", Err("UNSET_VAR, which is not set")),
            ("{{env:}}", Err("unknown placeholder")),
            ("{{nope}}", Err("unknown placeholder {{nope}}")),
            ("{{task_dir", Err("unclosed placeholder")),
        ];
        for (text, want) in cases {
            match (p.fill_with(text, &env), want) {
                (Ok(got), Ok(want)) => assert_eq!(&got, want, "{text}"),
                (Err(got), Err(want)) => assert!(got.contains(want), "{text}: {got}"),
                (got, want) => panic!("{text}: got {got:?}, want {want:?}"),
            }
        }
    }

    #[test]
    fn the_task_table_is_laid_over_the_config() {
        let base = AgentConfig::default();
        let overlay: toml::Table = toml::from_str(
            "[mcp]\nenabled = true\n[context]\ncompact_percent = 50\n[agent]\nmax_steps = 9\n",
        )
        .unwrap();
        let config = apply_config(&base, &places().fill_table(&overlay).unwrap()).unwrap();
        assert!(config.mcp.enabled);
        assert_eq!(config.context.compact_percent, 50);
        assert_eq!(config.agent.max_steps, 9);
        assert_eq!(
            config.tools, base.tools,
            "untouched sections keep their values"
        );

        let typo: toml::Table = toml::from_str("[mcp]\nenabeld = true\n").unwrap();
        let err = apply_config(&base, &typo).unwrap_err();
        assert!(err.contains("enabeld"), "{err}");
    }

    #[test]
    fn merge_replaces_leaves_and_merges_tables() {
        let mut base: toml::Table = toml::from_str("a = 1\n[t]\nx = 1\ny = [1]\n").unwrap();
        let over: toml::Table = toml::from_str("a = 2\n[t]\ny = [2, 3]\nz = 'new'\n").unwrap();
        merge(&mut base, &over);
        let want: toml::Table =
            toml::from_str("a = 2\n[t]\nx = 1\ny = [2, 3]\nz = 'new'\n").unwrap();
        assert_eq!(base, want);
    }

    #[test]
    #[cfg(unix)]
    fn home_files_are_copied_with_placeholders_and_modes() {
        use std::os::unix::fs::PermissionsExt as _;

        use crate::workdir::TempDir;
        let src = TempDir::new("home-src").unwrap();
        std::fs::create_dir_all(src.path().join("skills/s")).unwrap();
        std::fs::write(
            src.path().join("mcp.json"),
            r#"{"mcpServers":{"f":{"command":"{{task_dir}}/fake.py"}}}"#,
        )
        .unwrap();
        std::fs::write(src.path().join("skills/s/SKILL.md"), "in {{work}}").unwrap();
        std::fs::write(src.path().join("blob.bin"), [0xff, 0xfe, b'{', b'{']).unwrap();
        let hook = src.path().join("hook.sh");
        std::fs::write(&hook, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let dst = TempDir::new("home-dst").unwrap();
        copy_home(src.path(), dst.path(), &places()).unwrap();
        let read = |p: &str| std::fs::read_to_string(dst.path().join(p)).unwrap();
        assert!(read("mcp.json").contains("/suite/t/fake.py"));
        assert_eq!(read("skills/s/SKILL.md"), "in /tmp/w");
        assert_eq!(
            std::fs::read(dst.path().join("blob.bin")).unwrap(),
            [0xff, 0xfe, b'{', b'{']
        );
        let mode = std::fs::metadata(dst.path().join("hook.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "still executable");

        std::fs::write(src.path().join("bad.json"), "{{nope}}").unwrap();
        let err = copy_home(src.path(), dst.path(), &places()).unwrap_err();
        assert!(err.contains("bad.json") && err.contains("nope"), "{err}");
    }
}
