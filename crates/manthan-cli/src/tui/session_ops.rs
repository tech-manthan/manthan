//! The loop's side of the terminal features: what their actions do to the session (answers,
//! rewinds, memory lines, images), the `/mcp` and `/sandbox` panels, the status line's
//! outside parts, and the notification when a long turn ends.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use manthan_agent_protocol::{
    ImageSource, Op, PermissionMode, ThreadId, UnixMillis, UserContent,
};
use manthan_store::ProjectKey;

use super::app::{self, Action, App};
use super::picker::Picker;
use super::{Background, REAL_TERMINAL, Session, keybindings, statusline, vim};

/// Sets up what the features need once the runtime is built: the working directory, the
/// output style, key bindings, vim mode and the status line.
pub(super) fn setup(s: &mut Session, app: &mut App) {
    let rt = &s.runtime;
    app.cwd = Some(rt.project.cwd.clone());
    app.output_style = rt
        .extensions
        .skills
        .style
        .as_ref()
        .map(|st| st.name.clone())
        .filter(|n| n != "default");
    if app.settings.paste_images && !rt.config.media.enabled {
        app.blocks.push(app::Block::Warning(
            "images put into the input need [media] enabled = true in config.toml; until then \
             they are not sent"
                .into(),
        ));
    }
    if app.settings.vim_mode {
        app.vim = Some(vim::Vim::default());
    }
    if app.settings.keybindings {
        let path = rt.home.root().join(keybindings::FILE);
        let (bindings, warnings) = keybindings::KeyBindings::load(&path);
        app.bindings = bindings;
        for w in warnings {
            app.blocks.push(app::Block::Warning(w));
        }
    }
    let (command, warning) = statusline::choose(
        rt.settings.status_line.as_ref(),
        rt.trusted,
        &app.settings.status_line_command,
        app.settings.status_line_refresh_ms,
    );
    s.status_command = command;
    if let Some(w) = warning {
        app.blocks.push(app::Block::Warning(w));
    }
    app.status_dirty = true;
}

/// The actions the features add.
pub(super) async fn perform(s: &mut Session, app: &mut App, action: Action) {
    match action {
        Action::SendWith(text, parts) => {
            let context = std::mem::take(&mut s.shell_context);
            let mut input = super::user_input_with(&text, context);
            for part in parts {
                match part {
                    UserContent::Image {
                        source: ImageSource::Path { path },
                    } => match read_image(&path) {
                        Ok(source) => input.content.push(UserContent::Image { source }),
                        Err(e) => return app.error(e),
                    },
                    other => input.content.push(other),
                }
            }
            s.submit(app, Op::StartTurn { input }).await;
        }
        Action::Answer {
            request_id,
            response,
        } => {
            let Some(thread) = &s.thread else {
                return app.error("no session to answer");
            };
            if let Err(e) = thread
                .submit(Op::ProvideInput {
                    request_id,
                    response,
                })
                .await
            {
                app.error(e.message);
            }
        }
        Action::OpenRewind => open_rewind(s, app).await,
        Action::Rewind {
            checkpoint_id,
            scope,
            before,
        } => {
            let Some(thread) = &s.thread else {
                return app.error("no session yet");
            };
            if app.running {
                return app.error("a turn is running; interrupt it first (Esc)");
            }
            let op = if before {
                Op::RewindBefore {
                    checkpoint_id,
                    scope,
                }
            } else {
                Op::Rewind {
                    checkpoint_id,
                    scope,
                }
            };
            if let Err(e) = thread.submit(op).await
            {
                app.error(e.message);
            }
        }
        Action::ResumeSession(id) => {
            if let Err(e) = resume(s, app, id).await {
                app.error(e.to_string());
            }
        }
        Action::AddMemory(note) => {
            match super::memory_line::append(&s.runtime.project.root, &note) {
                Ok(path) => app.notice(format!(
                    "added to {} (the agent reads it from the next session)",
                    path.file_name()
                        .map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
                )),
                Err(e) => app.error(e),
            }
        }
        Action::PasteImage => {
            let tx = s.background.clone();
            app.status_notice = Some("reading the clipboard…".into());
            tokio::spawn(async move {
                let _ = tx.send(Background::ClipboardImage(
                    super::images::clipboard_png().await,
                ));
            });
        }
        _ => {}
    }
}

/// The image at `path` as base64, so the model gets it even when the file moves.
fn read_image(path: &std::path::Path) -> Result<ImageSource, String> {
    let media_type = super::images::image_type(path)
        .ok_or_else(|| format!("{}: not an image the model takes", path.display()))?;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > super::images::MAX_CLIPBOARD_BYTES as u64 {
        return Err(format!("{}: larger than 20 MB", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(ImageSource::Base64 {
        media_type: media_type.to_owned(),
        data: super::images::base64(&bytes),
    })
}

/// Opens session `id` (the resume picker).
pub(super) async fn resume(s: &mut Session, app: &mut App, id: ThreadId) -> Result<(), crate::error::CliError> {
    if app.running {
        return Err(crate::error::CliError::Config(
            "a turn is running; interrupt it first (Esc)".into(),
        ));
    }
    app.turn_prompts.clear();
    app.questions.clear();
    s.open(app, Some(id)).await
}

/// Esc Esc: the session's checkpoints as a list to choose from.
async fn open_rewind(s: &Session, app: &mut App) {
    let Some(thread) = &s.thread else {
        return app.notice("nothing to rewind yet");
    };
    let list =
        match manthan_store::SessionStore::checkpoints(&*s.runtime.sessions, thread.id()).await {
            Ok(list) => list,
            Err(e) => return app.error(e.to_string()),
        };
    let now = manthan_protocol::time::Clock::now(&manthan_protocol::time::SystemClock);
    let prompts = app.turn_prompts.clone();
    let picker = Picker::rewind(&list, &|turn| prompts.get(&turn).cloned(), now);
    app.open_picker(picker, "no checkpoints yet: they are made when the agent changes files");
}

/// `--resume` without an id: the project's sessions as a list.
pub(super) async fn open_resume_picker(s: &Session, app: &mut App) {
    let key = ProjectKey::for_root(&s.runtime.project.root);
    match crate::sessions::list(&*s.runtime.sessions, Some(key), 50).await {
        Ok(list) => {
            let now = UnixMillis(crate::files::now_ms());
            app.open_picker(
                Picker::resume(&list, now),
                "no earlier session in this project; starting a new one",
            );
        }
        Err(e) => app.error(e.to_string()),
    }
}

/// `/mcp`, `/mcp login <server>`.
pub(super) fn mcp_command(s: &Session, app: &mut App, arg: Option<&str>) {
    let words: Vec<&str> = arg.unwrap_or_default().split_whitespace().collect();
    match words.as_slice() {
        [] => app.panel(
            "MCP servers",
            super::mcp::panel_lines(
                s.runtime.config.mcp.enabled,
                &s.runtime.mcp_servers,
                &app.mcp_servers,
            ),
        ),
        ["login", name] => mcp_login(s, app, (*name).to_owned()),
        _ => app.error("use /mcp, or /mcp login <server>"),
    }
}

/// Signs in to an MCP server off the loop: the address to open is shown as a notice, and the
/// next turn connects with the new token.
fn mcp_login(s: &Session, app: &mut App, name: String) {
    if !s.runtime.config.mcp.enabled {
        return app.error("MCP is off: set [mcp] enabled = true in config.toml");
    }
    if s.mcp_login_busy.swap(true, Ordering::SeqCst) {
        return app.error("a sign-in is already waiting for the browser");
    }
    let busy = Arc::clone(&s.mcp_login_busy);
    let rt = &s.runtime;
    let home = rt.home.clone();
    let config = rt.config.clone();
    let settings = Arc::clone(&rt.settings);
    let project = rt.project.clone();
    let trusted = rt.trusted;
    let plugins = rt.extensions.plugin_mcp.clone();
    let tx = s.background.clone();
    app.notice(format!("signing in to {name}…"));
    tokio::spawn(async move {
        let mut warnings = Vec::new();
        let setup = super::mcp::session_setup(
            &config,
            &settings,
            &home,
            &project,
            trusted,
            &plugins,
            None,
            &mut warnings,
        );
        let servers = setup.map(|s| s.servers).unwrap_or_default();
        let shown = tx.clone();
        let result = super::mcp::sign_in(
            &home,
            &servers,
            &name,
            Duration::from_secs(300),
            |url| {
                let _ = shown.send(Background::Notice(format!(
                    "open this address to sign in to {name}: {url}"
                )));
            },
        )
        .await;
        let _ = tx.send(match result {
            Ok(line) => Background::Notice(line),
            Err(e) => Background::Error(e.to_string()),
        });
        busy.store(false, Ordering::SeqCst);
    });
}

/// `/sandbox`: the mechanism is checked off the loop (it may start a program once).
pub(super) fn sandbox_command(s: &Session, app: &mut App) {
    app.notice("checking the sandbox…");
    let config = s.runtime.config.sandbox.clone();
    let settings = s.runtime.settings.effective_sandbox();
    let session = s.runtime.sandbox.clone();
    let tx = s.background.clone();
    tokio::spawn(async move {
        let status = tokio::task::spawn_blocking({
            let config = config.clone();
            move || manthan_sandbox::detect(&config).status()
        })
        .await
        .unwrap_or_else(|e| manthan_sandbox::SandboxStatus::Unavailable {
            reason: e.to_string(),
        });
        let report = super::sandbox::report(&config, &settings, session.as_ref(), status);
        let _ = tx.send(Background::Panel {
            title: "Sandbox".into(),
            lines: super::sandbox::lines(&report),
        });
    });
}

/// On each tick: the branch, the quota and the status line command, when something changed
/// or the command's refresh time passed.
pub(super) fn tick(s: &mut Session, app: &mut App) -> bool {
    let mut changed = false;
    let dirty = std::mem::take(&mut app.status_dirty);
    if dirty && app.settings.status_git_branch {
        let branch = statusline::git_branch(&s.runtime.project.root);
        if branch != app.status.branch {
            app.status.branch = branch;
            changed = true;
        }
    }
    if dirty && app.settings.status_quota && !app.running {
        let home = s.runtime.home.root().to_path_buf();
        let server = s.runtime.config.server.url.clone();
        let tx = s.background.clone();
        tokio::spawn(async move {
            let text = match super::panels::fetch_account(&home, server.as_ref()).await {
                Some(account) => (
                    account.as_ref().ok().and_then(statusline::quota_left),
                    statusline::quota_text(&account),
                ),
                None => (None, "not signed in".to_owned()),
            };
            let _ = tx.send(Background::Quota(text.0, text.1));
        });
    }
    if let Some(command) = s.status_command.clone() {
        let due = dirty
            || s
                .status_ran
                .is_none_or(|t| t.elapsed() >= command.refresh);
        if due && !s.status_running.swap(true, Ordering::SeqCst) {
            s.status_ran = Some(Instant::now());
            let input = status_input(s, app);
            let cwd = s.runtime.project.cwd.clone();
            let running = Arc::clone(&s.status_running);
            let tx = s.background.clone();
            tokio::spawn(async move {
                let line = statusline::run(&command.command, &input, &cwd).await;
                running.store(false, Ordering::SeqCst);
                let _ = tx.send(Background::StatusLine(line));
            });
        }
    }
    changed
}

fn status_input(s: &Session, app: &App) -> statusline::StatusInput {
    let mode = serde_json::to_value(app.mode)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| PermissionMode::Default.to_string());
    statusline::StatusInput {
        session_id: app.thread.map(|t| t.to_string()),
        model: app.model.as_ref().map(crate::config::model_label),
        mode,
        cwd: s.runtime.project.cwd.display().to_string(),
        project_root: s.runtime.project.root.display().to_string(),
        git_branch: statusline::git_branch(&s.runtime.project.root),
        context_used_tokens: app.context.as_ref().map(|c| c.used_tokens),
        context_limit_tokens: app.context.as_ref().map(|c| c.limit_tokens),
        quota_left_tokens: app.status.quota_left,
        output_style: app.output_style.clone(),
        running: app.running,
    }
}

/// Results of the features' background work.
pub(super) fn on_background(app: &mut App, done: Background) {
    match done {
        Background::StatusLine(Ok(line)) => {
            app.status.line = (!line.is_empty()).then_some(line);
        }
        Background::StatusLine(Err(e)) => {
            // Shown once, in the transcript; the built-in line stays.
            if app.status.line.is_some() || !app.status.failed {
                app.blocks.push(app::Block::Warning(e));
            }
            app.status.failed = true;
            app.status.line = None;
        }
        Background::Quota(left, text) => {
            app.status.quota_left = left;
            app.status.quota = Some(text);
        }
        Background::ClipboardImage(Ok(png)) => app.add_clipboard_image(&png),
        Background::ClipboardImage(Err(e)) => app.error(format!("no image pasted: {e}")),
        _ => {}
    }
}

/// Writes a pending notification to the terminal (only a real one: tests read
/// [`App::notified`]).
pub(super) fn notify(app: &mut App) {
    let Some(body) = app.notification.take() else {
        return;
    };
    if REAL_TERMINAL.load(Ordering::SeqCst) {
        use std::io::Write as _;
        let mut out = std::io::stdout();
        let _ = out.write_all(super::notify::sequence("Manthan", &body).as_bytes());
        let _ = out.flush();
    }
    app.notified.push(body);
}
