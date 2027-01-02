//! Hooks, skills, custom commands, output styles and plugins in the CLI: loading them from the
//! settings files and an installed plugin, the `/hooks` and `/skills` panels (snapshots),
//! `manthan plugin ...` run as the real binary, and the real binary in a pseudo-terminal where
//! a plugin's command, skill and hook all reach the model.

#![allow(clippy::too_many_lines, clippy::assert_is_empty)]

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use manthan_agent_core::AgentConfig;
use manthan_cli::extensions;
use manthan_cli::flags::FlagsCache;
use manthan_cli::project::Project;
use manthan_cli::tui::app::App;
use manthan_cli::tui::extensions as panels;
use manthan_cli::tui::render;
use manthan_extensibility::plugins::sign;
use manthan_extensibility::testing::marketplace::write_marketplace;
use manthan_store::ManthanHome;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::text::Span;
use serde_json::json;
use support::TempDir;
use support::chat::{ChatMock, Step};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_manthan"))
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A home with a config, a project, a signed marketplace and its key.
struct Rig {
    home: TempDir,
    project: TempDir,
    market: TempDir,
    public: String,
    managed: PathBuf,
    // Keeps the mock model server running; only the unix TUI test reads its requests.
    #[cfg_attr(not(unix), allow(dead_code))]
    mock: ChatMock,
}

impl Rig {
    fn new(script: Vec<Step>, switches: bool) -> Self {
        let home = TempDir::new("ext-home");
        let project = TempDir::new("ext-project");
        let market = TempDir::new("ext-market");
        std::fs::create_dir_all(project.0.join(".git")).unwrap();
        let (pem, public) = sign::generate_key().unwrap();
        let plugin = write_marketplace(&market.0, "1.0.0");
        let key = market.0.join("key.pem");
        std::fs::write(&key, pem).unwrap();
        sign::sign(&plugin, &sign::read_key(&key).unwrap()).unwrap();
        std::fs::remove_file(&key).unwrap();
        let mock = ChatMock::start(script);
        let on = if switches { "true" } else { "false" };
        write(
            &home.0.join(".manthan/config.toml"),
            &format!(
                r#"model = {{ provider = "local", model = "tiny" }}

[providers.local]
kind = "openai-compatible"
base_url = "{}/v1"
max_retries = 0
first_byte_timeout = 10

[providers.local.models.tiny]
context_window = 8192
max_output_tokens = 1024
tool_calling = true

[agent]
retry_backoff_ms = 0

[store]
sync_transcripts = false

[hooks]
enabled = {on}

[skills]
enabled = {on}

[commands]
enabled = {on}

[plugins]
enabled = {on}
trusted_keys = ["{public}"]
"#,
                mock.url()
            ),
        );
        let managed = home.0.join("managed-settings.json");
        Self {
            home,
            project,
            market,
            public,
            managed,
            mock,
        }
    }

    fn manthan_home(&self) -> PathBuf {
        self.home.0.join(".manthan")
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("HOME", self.home.0.display().to_string()),
            (
                "MANTHAN_CLI_HOME",
                self.manthan_home().display().to_string(),
            ),
            (
                "MANTHAN_CLI_MANAGED_SETTINGS",
                self.managed.display().to_string(),
            ),
            ("LANG", "en_US.UTF-8".to_owned()),
        ]
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(bin())
            .args(args)
            .current_dir(&self.project.0)
            .env_clear()
            .envs(support::system_env())
            .envs(self.env())
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn ok(&self, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        assert_eq!(code, 0, "manthan {args:?}: {out}{err}");
        out
    }

    fn user_settings(&self) -> serde_json::Value {
        let text = std::fs::read_to_string(self.manthan_home().join("settings.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }
}

#[test]
fn plugin_commands_add_install_switch_and_remove() {
    let rig = Rig::new(vec![], true);
    let market = rig.market.0.display().to_string();
    let out = rig.ok(&["plugin", "marketplace", "add", &market]);
    assert!(out.contains("added marketplace acme (1 plugins)"), "{out}");
    assert!(out.contains("review-kit@acme  Review helpers"), "{out}");
    let out = rig.ok(&["plugin", "marketplace", "list"]);
    assert!(out.contains(&format!("acme  {market}")), "{out}");
    let out = rig.ok(&["plugin", "install", "review-kit@acme"]);
    assert!(
        out.contains("installed review-kit@acme 1.0.0 (signature verified)"),
        "{out}"
    );
    let out = rig.ok(&["plugin", "list"]);
    assert!(out.contains("review-kit@acme"), "{out}");
    assert!(out.contains(" off "), "{out}");
    rig.ok(&["plugin", "enable", "review-kit@acme"]);
    assert_eq!(
        rig.user_settings()["enabledPlugins"]["review-kit@acme"],
        true
    );
    assert!(rig.ok(&["plugin", "list"]).contains(" on "));
    rig.ok(&["plugin", "disable", "review-kit@acme"]);
    assert_eq!(
        rig.user_settings()["enabledPlugins"]["review-kit@acme"],
        false
    );
    let out = rig.ok(&["plugin", "update", "review-kit@acme"]);
    assert!(out.contains("review-kit@acme is at 1.0.0"), "{out}");
    rig.ok(&["plugin", "uninstall", "review-kit@acme"]);
    assert!(rig.ok(&["plugin", "list"]).contains("no plugins installed"));
    rig.ok(&["plugin", "marketplace", "remove", "acme"]);

    // Errors: an unknown plugin, a bad id, a missing source.
    let (code, _, err) = rig.run(&["plugin", "install", "nope@acme"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("no marketplace named acme"), "{err}");
    let (code, _, err) = rig.run(&["plugin", "install", "bad"]);
    assert_ne!(code, 0);
    assert!(err.contains("<plugin>@<marketplace>"), "{err}");
    let (code, _, err) = rig.run(&["plugin", "marketplace", "add", "no-such-folder"]);
    assert_eq!(code, 2, "{err}");
}

#[test]
fn plugins_stay_off_without_the_switch_and_unsigned_plugins_are_refused() {
    let rig = Rig::new(vec![], false);
    let (code, _, err) = rig.run(&["plugin", "list"]);
    assert_eq!(code, 2);
    assert!(err.contains("plugins are turned off"), "{err}");

    let rig = Rig::new(vec![], true);
    std::fs::remove_file(
        rig.market
            .0
            .join("plugins/review-kit/.manthan-plugin/plugin.sig"),
    )
    .unwrap();
    rig.ok(&[
        "plugin",
        "marketplace",
        "add",
        &rig.market.0.display().to_string(),
    ]);
    let (code, _, err) = rig.run(&["plugin", "install", "review-kit@acme"]);
    assert_eq!(code, 1);
    assert!(err.contains("not signed"), "{err}");
}

#[test]
fn keygen_sign_and_verify() {
    let rig = Rig::new(vec![], false);
    let key = rig.home.0.join("keys/signing.pem");
    let key_text = key.display().to_string();
    let out = rig.ok(&["plugin", "keygen", "--out", &key_text]);
    let public = out
        .lines()
        .find_map(|l| l.strip_prefix("public key: "))
        .unwrap()
        .to_owned();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&key).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let (code, _, err) = rig.run(&["plugin", "keygen", "--out", &key_text]);
    assert_eq!(code, 2, "an existing key is never overwritten: {err}");
    let plugin = rig
        .market
        .0
        .join("plugins/review-kit")
        .display()
        .to_string();
    let out = rig.ok(&["plugin", "sign", &plugin, "--key", &key_text]);
    assert!(out.contains(&format!("signed with {public}")), "{out}");
    let out = rig.ok(&["plugin", "verify", &plugin, "--key", &public]);
    assert!(out.contains("review-kit: signed by"), "{out}");
    // The configured trusted key is the earlier one: this signature is not trusted.
    let (code, _, err) = rig.run(&["plugin", "verify", &plugin]);
    assert_eq!(code, 1);
    assert!(err.contains("not in plugins.trusted_keys"), "{err}");
    assert_ne!(public, rig.public);
}

fn config(on: bool) -> AgentConfig {
    let mut config = AgentConfig::default();
    config.hooks.enabled = on;
    config.skills.enabled = on;
    config.commands.enabled = on;
    config
}

fn sample(project: &Path, home: &Path) {
    write(
        &home.join("settings.json"),
        &json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "./check.sh", "timeout": 5}]}]}}).to_string(),
    );
    write(
        &project.join(".manthan/settings.json"),
        &json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "npm test"}]}]}, "outputStyle": "concise"}).to_string(),
    );
    write(
        &project.join(".manthan/skills/pdf-forms/SKILL.md"),
        "---\nname: pdf-forms\ndescription: Fill PDF forms.\nallowed-tools: [\"Bash(python3 fill.py:*)\"]\n---\nBody\n",
    );
    write(
        &home.join("skills/changelog/SKILL.md"),
        "---\nname: changelog\ndescription: Write the changelog.\n---\nBody\n",
    );
    write(
        &project.join(".manthan/commands/fix.md"),
        "---\ndescription: Fix an issue\nargument-hint: <issue>\nallowed-tools: [\"Read\"]\n---\nFix $1\n",
    );
    write(&home.join("commands/standup.md"), "Write my standup\n");
    write(&home.join("skills/broken/SKILL.md"), "no front matter\n");
}

fn load(project: &Path, home: &Path, trusted: bool, on: bool) -> extensions::Extensions {
    let project = Project {
        cwd: project.to_path_buf(),
        root: project.to_path_buf(),
    };
    extensions::load(
        &ManthanHome::new(home),
        &project,
        trusted,
        &config(on),
        &FlagsCache::default(),
    )
}

#[test]
fn extensions_load_from_the_settings_layers_and_folders() {
    let home = TempDir::new("ext-load-home");
    let project = TempDir::new("ext-load-project");
    sample(&project.0, &home.0);
    let ext = load(&project.0, &home.0, true, true);
    assert_eq!(ext.hooks.hooks().len(), 2);
    assert_eq!(ext.skills.skills.len(), 2);
    assert_eq!(
        ext.skills.skills[0].meta.allowed_tools,
        ["Bash(python3 fill.py:*)"]
    );
    assert_eq!(
        ext.skills.style.as_ref().map(|s| s.name.as_str()),
        Some("concise")
    );
    assert!(
        ext.warnings.iter().any(|w| w.contains("broken")),
        "{:?}",
        ext.warnings
    );
    let menu = ext.menu_commands(&config(true));
    assert_eq!(
        menu,
        vec![
            ("/fix".to_owned(), "<issue>  Fix an issue".to_owned(), true),
            ("/standup".to_owned(), "Write my standup".to_owned(), false),
        ]
    );
    assert!(ext.menu_commands(&config(false)).is_empty());

    // Not trusted: the project's settings are not read, and its files allow nothing more.
    let untrusted = load(&project.0, &home.0, false, true);
    assert_eq!(untrusted.hooks.hooks().len(), 1);
    assert!(untrusted.skills.style.is_none());
    assert!(untrusted.skills.skills[0].meta.allowed_tools.is_empty());
    assert!(untrusted.skills.commands[0].meta.allowed_tools.is_empty());
    let lines = panels::hooks_panel(&untrusted, &config(true)).join("\n");
    assert!(lines.contains("not trusted"), "{lines}");

    // An output style that does not exist is a warning.
    write(
        &project.0.join(".manthan/settings.local.json"),
        "{\"outputStyle\": \"pirate\"}",
    );
    let ext = load(&project.0, &home.0, true, true);
    assert!(
        ext.warnings
            .iter()
            .any(|w| w.contains("outputStyle \"pirate\"")),
        "{:?}",
        ext.warnings
    );
}

#[test]
fn output_style_is_saved_in_the_local_settings() {
    let home = TempDir::new("ext-style-home");
    let project = TempDir::new("ext-style-project");
    write(
        &project.0.join(".manthan/settings.local.json"),
        "{\"model\": \"local/tiny\"}",
    );
    let ext = load(&project.0, &home.0, true, true);
    assert_eq!(
        panels::choose_style(&ext, &project.0, "Explanatory").unwrap(),
        "explanatory"
    );
    let saved: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(project.0.join(".manthan/settings.local.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        saved,
        json!({"model": "local/tiny", "outputStyle": "explanatory"})
    );
    let err = panels::choose_style(&ext, &project.0, "pirate")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("available: default, concise, explanatory"),
        "{err}"
    );
    let lines = panels::styles_panel(&ext).join("\n");
    assert!(lines.contains("* default"), "{lines}");
}

fn draw(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| render::draw(f, app)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buffer.area.height {
        let mut row = String::new();
        let mut x = 0;
        while x < buffer.area.width {
            let symbol = buffer[(x, y)].symbol();
            row.push_str(symbol);
            x += u16::try_from(Span::raw(symbol.to_owned()).width().max(1)).unwrap_or(1);
        }
        out.push_str(row.trim_end());
        out.push('\n');
    }
    out
}

fn snapshot(name: &str, screen: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, screen).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run with UPDATE_SNAPSHOTS=1 to write it",
            path.display()
        )
    });
    pretty_assertions::assert_eq!(expected, screen, "snapshot {name}");
}

#[test]
fn hooks_and_skills_panels_snapshots() {
    let home = TempDir::new("ext-snap-home");
    let project = TempDir::new("ext-snap-project");
    sample(&project.0, &home.0);
    let ext = load(&project.0, &home.0, true, true);
    for (name, title, lines) in [
        (
            "hooks-panel",
            "Hooks",
            panels::hooks_panel(&ext, &config(true)),
        ),
        (
            "skills-panel",
            "Skills and commands",
            panels::skills_panel(&ext, &config(true)),
        ),
        ("styles-panel", "Output styles", panels::styles_panel(&ext)),
        (
            "plugin-panel",
            "Plugins",
            panels::plugin_panel(&ext, &config(false)),
        ),
    ] {
        let mut app = App::new("/work/project".into(), false, true);
        app.starting = false;
        app.panel(title, lines);
        snapshot(&format!("{name}-100x30"), &draw(&app, 100, 30));
    }
    // Off: the panel says how to switch it on.
    let lines = panels::hooks_panel(&ext, &config(false)).join("\n");
    assert!(lines.contains("[hooks] enabled = true"), "{lines}");
}

#[test]
fn custom_commands_show_in_the_menu_and_go_to_the_agent() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use manthan_cli::tui::app::Action;
    let key = |c| KeyEvent::new(c, KeyModifiers::NONE);
    let mut app = App::new("/work/project".into(), false, true);
    app.starting = false;
    app.custom_commands = vec![
        ("/fix".to_owned(), "<issue>  Fix an issue".to_owned(), true),
        ("/standup".to_owned(), "Write my standup".to_owned(), false),
    ];
    for c in "/fi".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    let menu = app.menu.as_ref().unwrap();
    assert!(
        menu.items
            .iter()
            .any(|i| i.value == "/fix" && i.detail.contains("Fix an issue"))
    );
    // Enter on a command that takes arguments waits for them.
    let picked = app.on_key(key(KeyCode::Enter));
    assert!(picked.is_empty());
    assert_eq!(app.input, "/fix ");
    for c in "42".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    app.menu = None;
    assert_eq!(
        app.on_key(key(KeyCode::Enter)),
        vec![Action::Send("/fix 42".into())]
    );
    // Built-in commands still win, and unknown ones are errors.
    for c in "/nope".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    app.menu = None;
    assert!(app.on_key(key(KeyCode::Enter)).is_empty());
}

#[cfg(unix)]
fn last_request_text(mock: &ChatMock) -> String {
    mock.requests()
        .last()
        .map(ToString::to_string)
        .unwrap_or_default()
}

/// The whole path in the real binary: a plugin from a local marketplace (installed with
/// `manthan plugin install`, switched on in the managed settings file), its command typed in
/// the TUI, its hook's context and skill listing in what the model gets, and the panels.
#[cfg(unix)]
#[test]
fn a_plugin_command_skill_and_hook_reach_the_model_in_the_tui() {
    use manthan_extensibility::testing::marketplace::HOOK_CONTEXT;
    use support::pty::{Term, keys};

    let rig = Rig::new(vec![Step::text("Hello Ada!")], true);
    rig.ok(&[
        "plugin",
        "marketplace",
        "add",
        &rig.market.0.display().to_string(),
    ]);
    rig.ok(&["plugin", "install", "review-kit@acme"]);
    write(
        &rig.managed,
        &json!({
            "enabledPlugins": {"review-kit@acme": true},
            "hooks": {"UserPromptSubmit": [{"hooks": [{"type": "command", "command": "echo managed-context-line"}]}]}
        })
        .to_string(),
    );
    let term = Term::spawn(&bin(), &[], &rig.project.0, &rig.env(), 120, 40);
    term.wait_idle();
    term.type_text("/review-kit:g");
    let screen = term.wait_for("Greet someone");
    assert!(
        screen.text().contains("/review-kit:greet"),
        "{}",
        screen.text()
    );
    term.send(keys::TAB);
    term.wait_for("/review-kit:greet ");
    term.type_text("Ada");
    term.send(keys::ENTER);
    term.wait_for("Hello Ada!");
    term.wait_idle();
    let body = last_request_text(&rig.mock);
    assert!(body.contains("Say hello to Ada from review-kit."), "{body}");
    assert!(body.contains(HOOK_CONTEXT), "the plugin's hook ran: {body}");
    assert!(
        body.contains("managed-context-line"),
        "the managed hook ran: {body}"
    );
    assert!(
        body.contains("review-kit:lint-check: Check code style."),
        "the skill is listed: {body}"
    );
    assert!(
        body.contains("\"skill\""),
        "the skill tool is offered: {body}"
    );

    term.type_text("/hooks");
    term.send(keys::ENTER);
    let screen = term.wait_for("echo managed-context-line");
    let text = screen.text();
    assert!(text.contains("UserPromptSubmit"), "{text}");
    assert!(text.contains("plugin review-kit@acme"), "{text}");
    term.send(keys::ESC);
    term.type_text("/plugin");
    term.send(keys::ENTER);
    let screen = term.wait_for("MCP servers from plugins");
    assert!(
        screen.text().contains("kit-tools (review-kit@acme)"),
        "{}",
        screen.text()
    );
    term.send(keys::ESC);
    term.type_text("/skills");
    term.send(keys::ENTER);
    let screen = term.wait_for("Custom commands (1):");
    assert!(
        screen.text().contains("review-kit:lint-check"),
        "{}",
        screen.text()
    );
}

#[test]
fn org_policy_limits_marketplaces() {
    let rig = Rig::new(vec![], true);
    let config = rig.manthan_home().join("config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("\n[server]\nurl = \"https://manthan.example.org\"\n");
    std::fs::write(&config, text).unwrap();
    write(
        &rig.manthan_home().join("flags.json"),
        &json!({
            "server": "https://manthan.example.org",
            "fetched_at": i64::MAX / 2,
            "flags": {"agent.plugins.allowed_marketplaces": ["approved"]}
        })
        .to_string(),
    );
    let (code, _, err) = rig.run(&[
        "plugin",
        "marketplace",
        "add",
        &rig.market.0.display().to_string(),
    ]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("not allowed by your organization"), "{err}");
}
