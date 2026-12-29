//! `/hooks`, `/skills`, `/plugin` and `/output-style`, and custom commands in the menu.

use std::path::Path;

use manthan_agent_core::AgentConfig;
use manthan_extensibility::Source;
use manthan_extensibility::hooks::HookOrigin;

use super::app::App;
use super::suggest::Suggestion;
use crate::CliError;
use crate::extensions::Extensions;

impl App {
    /// Whether `text` starts with a custom command's name.
    pub fn is_custom_command(&self, text: &str) -> bool {
        let name = text.split_whitespace().next().unwrap_or_default();
        self.custom_commands.iter().any(|(n, _, _)| n == name)
    }

    /// Whether the custom command `name` takes arguments (it has an `argument-hint`).
    pub fn custom_takes_arguments(&self, name: &str) -> bool {
        self.custom_commands
            .iter()
            .any(|(n, _, args)| n == name && *args)
    }

    /// The custom commands as menu entries.
    pub fn custom_suggestions(&self) -> Vec<Suggestion> {
        self.custom_commands
            .iter()
            .map(|(name, detail, _)| Suggestion::new(name.clone(), detail.clone()))
            .collect()
    }
}

fn switch(on: bool, key: &str) -> String {
    format!("{key}: {}", if on { "on" } else { "off" })
}

fn source_label(source: &Source) -> String {
    match source {
        Source::Project => "project".to_owned(),
        Source::User => "user".to_owned(),
        Source::Plugin { id } => format!("plugin {id}"),
        Source::Builtin => "built in".to_owned(),
    }
}

/// `/hooks`.
pub fn hooks_panel(ext: &Extensions, config: &AgentConfig) -> Vec<String> {
    let mut lines = vec![switch(config.hooks.enabled, "hooks.enabled")];
    if !config.hooks.enabled {
        lines.push("Hooks do not run until `[hooks] enabled = true` is set in config.toml.".into());
    }
    if let Some(by) = ext.settings.hooks_disabled_by {
        lines.push(format!("disableAllHooks is set ({by:?} settings)").to_lowercase());
    }
    if ext.hooks.is_empty() {
        lines.push("no hooks configured".into());
    } else {
        lines.push(String::new());
        for hook in ext.hooks.hooks() {
            let matcher = hook
                .matcher
                .as_deref()
                .filter(|m| !m.is_empty())
                .unwrap_or("*");
            let origin = match &hook.origin {
                HookOrigin::Plugin { id, .. } => format!("plugin {id}"),
                other @ HookOrigin::Settings { .. } => other.label(),
            };
            let skipped = hook
                .skipped
                .as_ref()
                .map_or(String::new(), |s| format!("  [skipped: {}]", s.label()));
            lines.push(format!(
                "{:<17} {:<14} {}  ({origin}){skipped}",
                format!("{:?}", hook.event),
                matcher,
                hook.name()
            ));
        }
    }
    if !ext.trusted {
        lines.push(String::new());
        lines.push("This project's settings are not trusted: its hooks are not run.".into());
    }
    lines
}

/// `/skills`.
pub fn skills_panel(ext: &Extensions, config: &AgentConfig) -> Vec<String> {
    let mut lines = vec![
        switch(config.skills.enabled, "skills.enabled"),
        switch(config.commands.enabled, "commands.enabled"),
        String::new(),
    ];
    if ext.skills.skills.is_empty() {
        lines.push("no skills (put SKILL.md files in .manthan/skills/<name>/)".into());
    } else {
        lines.push(format!("Skills ({}):", ext.skills.skills.len()));
        for skill in &ext.skills.skills {
            lines.push(format!(
                "  {:<28} {:<20} {}",
                skill.qualified_name(),
                source_label(&skill.source),
                skill.meta.description
            ));
        }
    }
    lines.push(String::new());
    if ext.skills.commands.is_empty() {
        lines.push("no custom commands (put Markdown files in .manthan/commands/)".into());
    } else {
        lines.push(format!("Custom commands ({}):", ext.skills.commands.len()));
        for cmd in &ext.skills.commands {
            lines.push(format!(
                "  /{:<27} {:<20} {}",
                cmd.qualified_name(),
                source_label(&cmd.source),
                cmd.about()
            ));
        }
    }
    lines
}

/// `/plugin` without arguments: what this session loaded.
pub fn plugin_panel(ext: &Extensions, config: &AgentConfig) -> Vec<String> {
    let mut lines = vec![switch(config.plugins.enabled, "plugins.enabled")];
    if ext.plugins.is_empty() {
        lines.push("no plugins loaded in this session".into());
    } else {
        lines.push(String::new());
        for plugin in &ext.plugins {
            lines.push(format!(
                "{:<32} {:<10} {}",
                plugin.id,
                plugin.manifest.version.as_deref().unwrap_or("-"),
                plugin.manifest.description.as_deref().unwrap_or("")
            ));
        }
    }
    if !ext.plugin_mcp.is_empty() {
        let servers: Vec<String> = ext
            .plugin_mcp
            .iter()
            .flat_map(|m| m.servers.keys().map(move |s| format!("{s} ({})", m.plugin)))
            .collect();
        lines.push(format!("MCP servers from plugins: {}", servers.join(", ")));
    }
    lines.push(String::new());
    lines.push(
        "/plugin list | install <id> | enable <id> | disable <id> | update <id> | uninstall <id> \
         | marketplace add <source> | marketplace list"
            .into(),
    );
    lines
}

/// `/output-style` without a name: the styles, the current one marked.
pub fn styles_panel(ext: &Extensions) -> Vec<String> {
    let current = ext
        .skills
        .style
        .as_ref()
        .map_or("default", |s| s.name.as_str());
    let mut lines: Vec<String> = ext
        .styles
        .iter()
        .map(|s| {
            let mark = if s.name == current { "*" } else { " " };
            format!(
                "{mark} {:<20} {:<20} {}",
                s.name,
                source_label(&s.source),
                s.description
            )
        })
        .collect();
    lines.push(String::new());
    lines.push("Choose one with /output-style <name> (it applies from the next session).".into());
    lines
}

/// `/output-style <name>`: writes `outputStyle` to the project's local settings. The name it
/// was saved as.
pub fn choose_style(ext: &Extensions, project_root: &Path, name: &str) -> Result<String, CliError> {
    let Some(style) = manthan_extensibility::styles::find(&ext.styles, name) else {
        let names: Vec<&str> = ext.styles.iter().map(|s| s.name.as_str()).collect();
        return Err(CliError::Config(format!(
            "no output style named {name}; available: {}",
            names.join(", ")
        )));
    };
    let path = project_root.join(".manthan").join("settings.local.json");
    let mut root = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text)
            .map_err(|e| CliError::Config(format!("{}: {e}", path.display())))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(e) => {
            return Err(CliError::Io {
                path: path.clone(),
                source: e,
            });
        }
    };
    let Some(object) = root.as_object_mut() else {
        return Err(CliError::Config(format!(
            "{}: not a JSON object",
            path.display()
        )));
    };
    object.insert("outputStyle".into(), style.name.clone().into());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(CliError::io(parent))?;
    }
    let text = serde_json::to_string_pretty(&root).map_err(|e| CliError::Config(e.to_string()))?;
    std::fs::write(&path, format!("{text}\n")).map_err(CliError::io(&path))?;
    Ok(style.name.clone())
}
