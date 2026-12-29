//! `manthan plugin ...` and `/plugin ...`: marketplaces, installing and switching plugins,
//! and signing them (`docs/specs/agent-extensions.md` § Plugins and marketplaces).

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use manthan_agent_core::AgentConfig;
use manthan_extensibility::plugins::store::source_text;
use manthan_extensibility::plugins::{PluginStore, sign};
use manthan_settings::MarketplaceSource;
use manthan_store::ManthanHome;

use crate::CliError;
use crate::extensions::{plugin_store, settings};
use crate::flags::FlagsCache;
use crate::project::Project;

/// What `manthan plugin` does.
#[derive(Debug, Subcommand)]
pub enum PluginAction {
    /// Installed plugins, and whether each is on.
    List,
    /// Install `<plugin>@<marketplace>` (it starts disabled; `enable` turns it on).
    Install {
        /// `<plugin>@<marketplace>`.
        id: String,
    },
    /// Turn an installed plugin on (in `~/.manthan/settings.json`).
    Enable {
        /// `<plugin>@<marketplace>`.
        id: String,
    },
    /// Turn an installed plugin off.
    Disable {
        /// `<plugin>@<marketplace>`.
        id: String,
    },
    /// Fetch the marketplace again and install the plugin's current version.
    Update {
        /// `<plugin>@<marketplace>`.
        id: String,
    },
    /// Remove an installed plugin.
    Uninstall {
        /// `<plugin>@<marketplace>`.
        id: String,
    },
    /// Add, list or remove marketplaces.
    Marketplace {
        /// What to do.
        #[command(subcommand)]
        action: MarketplaceAction,
    },
    /// Make a signing key: writes the private key (PEM) and prints the public key to list in
    /// `plugins.trusted_keys`.
    Keygen {
        /// Where to write the private key (it must not exist).
        #[arg(long, value_name = "PATH")]
        out: PathBuf,
    },
    /// Sign a plugin folder (writes `.manthan-plugin/plugin.sig`).
    Sign {
        /// The plugin's folder.
        dir: PathBuf,
        /// The private key from `manthan plugin keygen`.
        #[arg(long, value_name = "PATH")]
        key: PathBuf,
    },
    /// Check a plugin folder's signature against `plugins.trusted_keys` (or `--key`).
    Verify {
        /// The plugin's folder.
        dir: PathBuf,
        /// A public key to trust instead of `plugins.trusted_keys` (repeatable).
        #[arg(long = "key", value_name = "PUBLIC_KEY")]
        keys: Vec<String>,
    },
}

/// `manthan plugin marketplace ...`.
#[derive(Debug, Subcommand)]
pub enum MarketplaceAction {
    /// Add a marketplace: a folder, a git repository, or the URL of a `marketplace.json`.
    Add {
        /// A folder path, a git URL, or an https URL ending in `.json`.
        source: String,
        /// The name to know it by (default: the name in its `marketplace.json`).
        #[arg(long)]
        name: Option<String>,
        /// For git: the branch, tag or commit.
        #[arg(long = "ref", value_name = "REF")]
        git_ref: Option<String>,
    },
    /// Known marketplaces and their plugins.
    List,
    /// Forget a marketplace (installed plugins stay).
    Remove {
        /// Its name.
        name: String,
    },
}

/// `/plugin <args>` parsed like `manthan plugin <args>`.
#[derive(Debug, Parser)]
#[command(name = "/plugin", no_binary_name = false, disable_help_flag = true)]
struct Slash {
    #[command(subcommand)]
    action: PluginAction,
}

/// Parses the arguments of `/plugin`.
pub fn parse_slash(args: &str) -> Result<PluginAction, String> {
    let words = std::iter::once("/plugin").chain(args.split_whitespace());
    Slash::try_parse_from(words)
        .map(|s| s.action)
        .map_err(|e| e.render().to_string().trim().to_owned())
}

/// What a plugin command needs.
pub struct PluginContext<'a> {
    /// The Manthan home.
    pub home: &'a ManthanHome,
    /// The config.
    pub config: &'a AgentConfig,
    /// Cached server flags (the marketplace policy).
    pub flags: &'a FlagsCache,
    /// The project (for its settings' extra marketplaces), if any.
    pub project: Option<&'a Project>,
    /// The project's settings are trusted.
    pub trusted: bool,
}

fn agent_error(e: impl std::fmt::Display) -> CliError {
    CliError::Agent(e.to_string())
}

/// What `source` names: an existing folder, an https `.json`, or a git repository.
pub fn parse_source(
    source: &str,
    git_ref: Option<String>,
    cwd: &Path,
) -> Result<MarketplaceSource, CliError> {
    let path = cwd.join(source);
    if path.is_dir() {
        let path = std::fs::canonicalize(&path).map_err(CliError::io(&path))?;
        if git_ref.is_some() {
            return Err(CliError::Config(
                "--ref is only for git marketplaces".into(),
            ));
        }
        return Ok(MarketplaceSource::Directory { path });
    }
    let is_url = source.contains("://") || source.starts_with("git@");
    if !is_url {
        return Err(CliError::Config(format!(
            "{source}: not a folder, a git URL or the URL of a marketplace.json"
        )));
    }
    let json = source.starts_with("http")
        && source
            .split(['?', '#'])
            .next()
            .is_some_and(|s| s.to_ascii_lowercase().ends_with(".json"));
    if json {
        if git_ref.is_some() {
            return Err(CliError::Config(
                "--ref is only for git marketplaces".into(),
            ));
        }
        return Ok(MarketplaceSource::Url {
            url: source.to_owned(),
        });
    }
    Ok(MarketplaceSource::Git {
        url: source.to_owned(),
        git_ref,
    })
}

fn require_switch(config: &AgentConfig) -> Result<(), CliError> {
    if config.plugins.enabled {
        Ok(())
    } else {
        Err(CliError::Config(
            "plugins are turned off: set `[plugins] enabled = true` in config.toml".into(),
        ))
    }
}

/// Runs `action`; the lines to print.
#[allow(clippy::too_many_lines)] // one arm per action
pub async fn run(
    ctx: &PluginContext<'_>,
    action: PluginAction,
    cwd: &Path,
) -> Result<Vec<String>, CliError> {
    match action {
        PluginAction::Keygen { out } => return keygen(&out),
        PluginAction::Sign { dir, key } => {
            let key = sign::read_key(&key).map_err(agent_error)?;
            let dir = cwd.join(dir);
            let signature = sign::sign(&dir, &key).map_err(agent_error)?;
            let digest = sign::digest_text(&dir).map_err(agent_error)?;
            return Ok(vec![format!(
                "signed with {}; sha256 {}",
                signature.key,
                sign::sha256_hex(&digest)
            )]);
        }
        PluginAction::Verify { dir, keys } => {
            let dir = cwd.join(dir);
            let keys = if keys.is_empty() {
                ctx.config.plugins.trusted_keys.clone()
            } else {
                keys
            };
            let name = manthan_extensibility::plugins::PluginManifest::load(&dir)
                .map(|m| m.name)
                .map_err(agent_error)?;
            let ok = sign::verify(&dir, &name, &keys).map_err(agent_error)?;
            return Ok(vec![format!(
                "{name}: signed by {} (sha256 {})",
                ok.key, ok.sha256
            )]);
        }
        _ => {}
    }
    require_switch(ctx.config)?;
    let mut warnings = Vec::new();
    let effective = match ctx.project {
        Some(project) => settings(ctx.home, project, ctx.trusted, &mut warnings),
        None => manthan_settings::Layers::new().merge(),
    };
    let store = plugin_store(ctx.home, ctx.config, ctx.flags, &effective);
    let mut lines = match action {
        PluginAction::List => {
            let installed = store.installed().await.map_err(agent_error)?;
            if installed.is_empty() {
                vec![
                    "no plugins installed (manthan plugin install <plugin>@<marketplace>)"
                        .to_owned(),
                ]
            } else {
                installed
                    .iter()
                    .map(|p| {
                        format!(
                            "{:<32} {:<10} {:<8} {}{}",
                            p.id,
                            p.manifest.version.as_deref().unwrap_or("-"),
                            if p.enabled { "on" } else { "off" },
                            p.manifest.description.as_deref().unwrap_or(""),
                            if p.verified { "" } else { "  (unsigned)" },
                        )
                    })
                    .collect()
            }
        }
        PluginAction::Install { id } => {
            let p = store.install(&id).await.map_err(agent_error)?;
            vec![format!(
                "installed {} {}{}; turn it on with `manthan plugin enable {}`",
                p.id,
                p.manifest.version.as_deref().unwrap_or(""),
                if p.verified {
                    " (signature verified)"
                } else {
                    " (not signed)"
                },
                p.id
            )]
        }
        PluginAction::Enable { id } => {
            store.set_enabled(&id, true).await.map_err(agent_error)?;
            vec![format!("{id} is on (from the next session)")]
        }
        PluginAction::Disable { id } => {
            store.set_enabled(&id, false).await.map_err(agent_error)?;
            vec![format!("{id} is off (from the next session)")]
        }
        PluginAction::Update { id } => {
            let p = store.update(&id).await.map_err(agent_error)?;
            vec![format!(
                "{} is at {}",
                p.id,
                p.manifest
                    .version
                    .as_deref()
                    .unwrap_or("its current version")
            )]
        }
        PluginAction::Uninstall { id } => {
            store.uninstall(&id).await.map_err(agent_error)?;
            vec![format!("uninstalled {id}")]
        }
        PluginAction::Marketplace { action } => match action {
            MarketplaceAction::Add {
                source,
                name,
                git_ref,
            } => {
                let source = parse_source(&source, git_ref, cwd)?;
                let index = store
                    .add_marketplace(name, source)
                    .await
                    .map_err(agent_error)?;
                let mut out = vec![format!(
                    "added marketplace {} ({} plugins)",
                    index.name,
                    index.plugins.len()
                )];
                out.extend(index.plugins.iter().map(|p| {
                    format!(
                        "  {}@{}  {}",
                        p.name,
                        index.name,
                        p.description.as_deref().unwrap_or("")
                    )
                }));
                out
            }
            MarketplaceAction::List => {
                let known = store.known().map_err(agent_error)?;
                let mut out = Vec::new();
                for (name, market) in &known {
                    out.push(format!("{name}  {}", source_text(&market.source)));
                }
                match store.marketplaces().await {
                    Ok(indexes) => {
                        for index in indexes {
                            for p in &index.plugins {
                                out.push(format!(
                                    "  {}@{}  {}",
                                    p.name,
                                    index.name,
                                    p.description.as_deref().unwrap_or("")
                                ));
                            }
                        }
                    }
                    Err(e) => out.push(format!("could not read a marketplace: {e}")),
                }
                if out.is_empty() {
                    out.push("no marketplaces (manthan plugin marketplace add <source>)".into());
                }
                out
            }
            MarketplaceAction::Remove { name } => {
                store.remove_marketplace(&name).map_err(agent_error)?;
                vec![format!("removed marketplace {name}")]
            }
        },
        PluginAction::Keygen { .. } | PluginAction::Sign { .. } | PluginAction::Verify { .. } => {
            Vec::new()
        }
    };
    lines.extend(warnings.into_iter().map(|w| format!("warning: {w}")));
    Ok(lines)
}

fn keygen(out: &Path) -> Result<Vec<String>, CliError> {
    if out.exists() {
        return Err(CliError::Config(format!(
            "{} exists; choose another path",
            out.display()
        )));
    }
    let (pem, public) = sign::generate_key().map_err(agent_error)?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(CliError::io(parent))?;
    }
    write_private(out, pem.as_bytes())?;
    Ok(vec![
        format!("private key written to {} (keep it secret)", out.display()),
        format!("public key: {public}"),
        "List the public key in `plugins.trusted_keys` to trust what it signs.".to_owned(),
    ])
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(CliError::io(path))?;
    file.write_all(bytes).map_err(CliError::io(path))
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(CliError::io(path))?;
    file.write_all(bytes).map_err(CliError::io(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_are_recognised() {
        let tmp = std::env::temp_dir();
        assert!(matches!(
            parse_source(".", None, &tmp).unwrap(),
            MarketplaceSource::Directory { .. }
        ));
        assert!(matches!(
            parse_source("https://plugins.example.org/marketplace.json", None, &tmp).unwrap(),
            MarketplaceSource::Url { .. }
        ));
        let MarketplaceSource::Git { url, git_ref } = parse_source(
            "https://git.example.org/acme/plugins.git",
            Some("v1".into()),
            &tmp,
        )
        .unwrap() else {
            panic!("not git")
        };
        assert_eq!(
            (url.as_str(), git_ref.as_deref()),
            ("https://git.example.org/acme/plugins.git", Some("v1"))
        );
        assert!(parse_source("no-such-folder-here", None, &tmp).is_err());
        assert!(parse_source(".", Some("v1".into()), &tmp).is_err());
    }

    #[test]
    fn slash_arguments_parse_like_the_command() {
        assert!(
            matches!(parse_slash("install kit@acme"), Ok(PluginAction::Install { id }) if id == "kit@acme")
        );
        assert!(matches!(
            parse_slash("marketplace list"),
            Ok(PluginAction::Marketplace {
                action: MarketplaceAction::List
            })
        ));
        assert!(parse_slash("explode").is_err());
    }
}
