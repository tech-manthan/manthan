//! The commands besides `serve`: `migrate`, `db copy`, `admin`, `flags`, `doctor`, `config show`, `version`.
//! Each opens what it needs, writes to `out`, and drains mail and usage before returning.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use manthan_auth::{Accounts as _, Caller, RequestMeta};
use manthan_config::{Loaded, MailerKind};
use manthan_db::{Actor, Database, Outcome, PageReq};
use manthan_gateway::ApiError;
use manthan_gateway::admin_flags::FlagStore;
use manthan_protocol::ids::{ApiKeyId, RequestId, UserId};
use manthan_protocol::manthan::admin::{CreateUserRequest, UpdateUserRequest};
use manthan_protocol::manthan::me::CreateInviteRequest;
use manthan_protocol::manthan::{Role, UserStatus};
use manthan_telemetry::{AuditEvent, AuditSink as _};
use serde_json::{Value, json};

use crate::boot::{Core, CoreOptions, Error, ensure_data_dir, fail};
use crate::cli::{AdminCommand, FlagsCommand};

/// The request facts of a command-line action.
fn cli_meta() -> RequestMeta {
    RequestMeta {
        request_id: RequestId::new_v7(),
        ip: None,
        user_agent: "manthan-server cli".to_owned(),
        origin: None,
    }
}

#[allow(clippy::needless_pass_by_value)] // used as `map_err(api)`
fn api(error: ApiError) -> Error {
    fail(format!("{}: {}", error.code.as_str(), error.message))
}

fn auth(error: manthan_auth::AuthError) -> Error {
    api(ApiError::from(error))
}

async fn core(loaded: Loaded, env: BTreeMap<String, String>) -> Result<Core, Error> {
    Box::pin(Core::start(loaded, env, CoreOptions::default())).await
}

/// `migrate`: applies pending migrations and lists them.
///
/// # Errors
/// The database cannot be opened or a migration fails.
pub async fn migrate(loaded: &Loaded, out: &mut dyn Write) -> Result<(), Error> {
    ensure_data_dir(&loaded.config.data.dir)?;
    let db = Database::connect(&loaded.config.database)
        .await
        .map_err(|e| fail(format!("database: {e}")))?;
    let applied = db.migrate().await?;
    db.close().await;
    if applied.is_empty() {
        writeln!(out, "the database is up to date")?;
    }
    for name in applied {
        writeln!(out, "applied {name}")?;
    }
    Ok(())
}

/// The first line of a file that holds a database URL.
fn url_from_file(path: &Path, flag: &str) -> Result<String, Error> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| fail(format!("{flag} {}: {e}", path.display())))?;
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        return Err(fail(format!(
            "{flag} {}: the file is empty",
            path.display()
        )));
    }
    Ok(line.to_owned())
}

/// `db copy`: copies a SQLite database into an empty PostgreSQL database and prints a line per
/// table. `configured` is `database.url` of the config, the source when `--from` is not given.
///
/// # Errors
/// What the copy refuses or what fails ([`manthan_db::CopyError`]); nothing is committed then.
pub async fn db_copy(
    args: &crate::cli::DbCopyArgs,
    configured: Option<manthan_config::Secret<String>>,
    out: &mut dyn Write,
) -> Result<(), Error> {
    let from = match (&args.from, &args.from_file, configured) {
        (Some(from), _, _) => from.clone(),
        (None, Some(file), _) => url_from_file(file, "--from-file")?,
        (None, None, Some(url)) => url.expose().clone(),
        (None, None, None) => return Err(fail("give --from or --from-file")),
    };
    let to = match (&args.to, &args.to_file) {
        (Some(to), _) => to.clone(),
        (None, Some(file)) => url_from_file(file, "--to-file")?,
        (None, None) => return Err(fail("give --to or --to-file")),
    };
    let options = manthan_db::CopyOptions {
        dry_run: args.dry_run,
        batch_rows: usize::try_from(args.batch_rows).unwrap_or(1000),
    };
    let report = manthan_db::copy_sqlite_to_postgres(&from, &to, options)
        .await
        .map_err(|e| fail(format!("db copy: {e}")))?;
    writeln!(
        out,
        "source: SQLite, {} migrations applied, held for writing during the copy",
        report.source_migrations
    )?;
    let migrations = report.target_migrations.len();
    match (report.dry_run, migrations) {
        (_, 0) => writeln!(out, "target: PostgreSQL, already migrated, no rows")?,
        (true, n) => writeln!(
            out,
            "target: PostgreSQL, empty; {n} migrations would be applied"
        )?,
        (false, n) => writeln!(out, "target: PostgreSQL, {n} migrations applied")?,
    }
    let width = report
        .tables
        .iter()
        .map(|t| t.table.len())
        .max()
        .unwrap_or(5)
        .max(5);
    writeln!(out, "{:<width$}  {:>10}  check", "table", "rows")?;
    for table in &report.tables {
        let check = if report.dry_run {
            "-"
        } else if table.verified {
            "same"
        } else {
            "DIFFERENT"
        };
        writeln!(out, "{:<width$}  {:>10}  {check}", table.table, table.rows)?;
    }
    let (rows, tables) = (report.rows(), report.tables.len());
    if report.dry_run {
        writeln!(
            out,
            "dry run: would copy {rows} rows in {tables} tables; nothing was written"
        )?;
    } else {
        if report.sequences_reset > 0 {
            writeln!(
                out,
                "{} sequences moved past the copied values",
                report.sequences_reset
            )?;
        }
        writeln!(
            out,
            "copied {rows} rows in {tables} tables; every row count and checksum matches"
        )?;
    }
    Ok(())
}

/// `admin …`.
///
/// # Errors
/// What the account operation refuses, with its error code.
pub async fn admin(
    loaded: Loaded,
    env: BTreeMap<String, String>,
    command: AdminCommand,
    stdin: &mut dyn std::io::BufRead,
    out: &mut dyn Write,
) -> Result<(), Error> {
    let mail_log = matches!(loaded.config.email.mailer, MailerKind::Log)
        .then(|| loaded.config.data.dir.join("mail.log"));
    let core = Box::pin(core(loaded, env)).await?;
    let result = match command {
        ban @ (AdminCommand::DisableUser { .. }
        | AdminCommand::EnableUser { .. }
        | AdminCommand::SignOut { .. }
        | AdminCommand::RevokeKeys { .. }) => ban_tools(&core, ban, &cli_meta(), out).await,
        other => run_admin(&core, other, stdin, out, mail_log.as_deref()).await,
    };
    core.finish().await;
    result
}

async fn run_admin(
    core: &Core,
    command: AdminCommand,
    stdin: &mut dyn std::io::BufRead,
    out: &mut dyn Write,
    mail_log: Option<&Path>,
) -> Result<(), Error> {
    let meta = cli_meta();
    let mailed = |out: &mut dyn Write| -> Result<(), Error> {
        if let Some(log) = mail_log {
            writeln!(out, "the mail is in {} (email.mailer = log)", log.display())?;
        }
        Ok(())
    };
    match command {
        AdminCommand::CreateUser {
            email,
            name,
            admin,
            plan,
            password_stdin,
        } => {
            let password = if password_stdin {
                let mut line = String::new();
                stdin.read_line(&mut line)?;
                let line = line.trim_end_matches(['\r', '\n']).to_owned();
                if line.is_empty() {
                    return Err(fail("no password on standard input"));
                }
                Some(line)
            } else {
                None
            };
            let send_reset_link = password.is_none();
            let req = CreateUserRequest {
                email,
                display_name: name,
                role: if admin { Role::Admin } else { Role::Member },
                plan,
                password,
                send_reset_link: Some(send_reset_link),
                // The operator vouches for the address; admins need a verified one.
                email_verified: Some(true),
            };
            let user = core
                .auth
                .create_user(&Caller::Cli, req, &meta)
                .await
                .map_err(auth)?;
            let user = &user.user;
            writeln!(
                out,
                "created {} <{}> as {:?}",
                user.id, user.email, user.role
            )?;
            if send_reset_link {
                writeln!(out, "a password reset link was sent")?;
                mailed(out)?;
            }
        }
        AdminCommand::Invite {
            role,
            plan,
            max_uses,
            expires_in,
            email,
            note,
        } => {
            let role: Role = serde_json::from_value(Value::String(role.clone()))
                .map_err(|_| fail(format!("--role {role:?}: expected member or admin")))?;
            let req = CreateInviteRequest {
                role: Some(role),
                plan,
                max_uses,
                expires_in,
                email,
                note,
            };
            let invite = core
                .auth
                .create_invite(&Caller::Cli, req, &meta)
                .await
                .map_err(auth)?;
            writeln!(out, "invite {} (shown once)", invite.invite.id)?;
            writeln!(out, "code: {}", invite.code)?;
            writeln!(out, "link: {}", invite.url)?;
        }
        AdminCommand::ResetPassword { email } => {
            let row = core
                .repos
                .users
                .get_by_email(&email.trim().to_lowercase())
                .await
                .map_err(|_| fail(format!("no user with the email {email:?}")))?;
            core.auth
                .send_password_reset(&Caller::Cli, UserId::from_uuid(row.id), &meta)
                .await
                .map_err(auth)?;
            writeln!(out, "a password reset link was sent to {}", row.email)?;
            mailed(out)?;
        }
        _ => unreachable!("the incident tools run in `ban_tools`"),
    }
    Ok(())
}

/// `admin disable-user`, `enable-user`, `sign-out`, `revoke-keys`: the incident tools for when
/// the console cannot be reached. Each goes through the accounts service, audited as `cli`.
async fn ban_tools(
    core: &Core,
    command: AdminCommand,
    meta: &RequestMeta,
    out: &mut dyn Write,
) -> Result<(), Error> {
    let meta = meta.clone();
    match command {
        AdminCommand::DisableUser { email } => {
            set_status(core, &email, UserStatus::Disabled, &meta).await?;
            writeln!(
                out,
                "{email} disabled: its sessions ended and its API keys no longer work"
            )?;
        }
        AdminCommand::EnableUser { email } => {
            set_status(core, &email, UserStatus::Active, &meta).await?;
            writeln!(out, "{email} enabled")?;
        }
        AdminCommand::SignOut { email } => {
            let row = user_by_email(core, &email).await?;
            let n = core
                .auth
                .revoke_sessions(&Caller::Cli, UserId::from_uuid(row.id), &meta)
                .await
                .map_err(auth)?;
            writeln!(out, "{} sessions of {} ended", n, row.email)?;
        }
        AdminCommand::RevokeKeys { email } => {
            let row = user_by_email(core, &email).await?;
            let mut revoked = 0_u32;
            let mut after = None;
            loop {
                let page = PageReq { limit: 200, after };
                let keys = core
                    .repos
                    .api_keys
                    .list_for_user(row.id, page)
                    .await
                    .map_err(|e| fail(format!("listing API keys: {e}")))?;
                for key in keys.items.iter().filter(|k| k.revoked_at.is_none()) {
                    core.auth
                        .revoke_api_key(&Caller::Cli, None, ApiKeyId::from_uuid(key.id), &meta)
                        .await
                        .map_err(auth)?;
                    revoked += 1;
                }
                if !keys.has_more {
                    break;
                }
                after = keys.items.last().map(|k| k.id);
            }
            writeln!(out, "{revoked} API keys of {} revoked", row.email)?;
        }
        _ => {}
    }
    Ok(())
}

/// Disables or enables an account through the accounts service (sessions revoked, audited).
async fn set_status(
    core: &Core,
    email: &str,
    status: UserStatus,
    meta: &RequestMeta,
) -> Result<(), Error> {
    let row = user_by_email(core, email).await?;
    let req = UpdateUserRequest {
        status: Some(status),
        ..UpdateUserRequest::default()
    };
    core.auth
        .update_user(&Caller::Cli, UserId::from_uuid(row.id), req, meta)
        .await
        .map_err(auth)?;
    Ok(())
}

/// The account with this email address (case does not matter).
async fn user_by_email(core: &Core, email: &str) -> Result<manthan_db::UserRow, Error> {
    core.repos
        .users
        .get_by_email(&email.trim().to_lowercase())
        .await
        .map_err(|_| fail(format!("no user with the email {email:?}")))
}

/// A command-line value: JSON if it parses, else a string (`open`, `30s`).
fn parse_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

/// `flags …`.
///
/// # Errors
/// Unknown keys, wrong values, database errors.
pub async fn flags(
    loaded: Loaded,
    env: BTreeMap<String, String>,
    command: FlagsCommand,
    out: &mut dyn Write,
) -> Result<(), Error> {
    let core = Box::pin(core(loaded, env)).await?;
    let result = run_flags(&core, command, out).await;
    core.finish().await;
    result
}

async fn run_flags(core: &Core, command: FlagsCommand, out: &mut dyn Write) -> Result<(), Error> {
    let store = FlagStore {
        flags: core.flags.as_ref(),
        repos: &core.repos,
    };
    let record = |action: &'static str, key: &str, details: Value| AuditEvent {
        actor: Actor::Cli,
        action,
        target_kind: "flag",
        target_id: key.to_owned(),
        outcome: Outcome::Success,
        ip: None,
        user_agent: None,
        request_id: None,
        details,
    };
    match command {
        FlagsCommand::List { prefix } => {
            for view in store.list(&prefix).await.map_err(api)? {
                let source = serde_json::to_value(view.source)?;
                let pending = if view.pending_restart {
                    "  (restart pending)"
                } else {
                    ""
                };
                writeln!(
                    out,
                    "{} = {}  [{}]{pending}",
                    view.key,
                    view.value,
                    source.as_str().unwrap_or_default()
                )?;
            }
        }
        FlagsCommand::Get { key } => {
            let view = store.view(&key).await.map_err(api)?;
            writeln!(out, "{}", serde_json::to_string_pretty(&view)?)?;
        }
        FlagsCommand::Set { key, value, note } => {
            let now = core.clock.now();
            let checked = store
                .check_override(&key, &parse_value(&value), &note)
                .await
                .map_err(api)?;
            // The override and its entry are one unit.
            let mut work = core.repos.atomic.begin().await?;
            let old = FlagStore::set_override(&mut *work, &key, &checked, None, now)
                .await
                .map_err(api)?;
            let new = &checked.0;
            let details = json!({"key": key, "old": old, "new": new});
            let event = record("flag.override.set", &key, details);
            work.audit(core.audit.row(event, now)).await?;
            work.commit().await?;
            writeln!(
                out,
                "{key} = {new} (override; a running server picks it up within seconds)"
            )?;
        }
        FlagsCommand::Clear { key } => {
            store.check_flag(&key).map_err(api)?;
            let mut work = core.repos.atomic.begin().await?;
            let old = work.clear_override(&key).await?;
            let details = json!({"key": key, "old": old});
            let event = record("flag.override.clear", &key, details);
            work.audit(core.audit.row(event, core.clock.now())).await?;
            work.commit().await?;
            writeln!(out, "{key}: override removed")?;
        }
        FlagsCommand::Explain { key, user } => {
            let explained = store.explain(&key, user.as_deref()).await.map_err(api)?;
            writeln!(out, "{}", serde_json::to_string_pretty(&explained)?)?;
        }
    }
    Ok(())
}

/// `config show`.
///
/// # Errors
/// Writing fails.
pub fn config_show(loaded: &Loaded, out: &mut dyn Write) -> Result<(), Error> {
    for entry in loaded.show() {
        writeln!(out, "{} = {}  # {}", entry.key, entry.value, entry.source)?;
    }
    Ok(())
}

/// `version`.
///
/// # Errors
/// Writing fails.
pub fn version(out: &mut dyn Write) -> Result<(), Error> {
    writeln!(out, "manthan-server {}", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}

/// `models …`.
///
/// # Errors
/// Catalog and database errors.
pub async fn catalog(
    loaded: Loaded,
    env: BTreeMap<String, String>,
    command: crate::cli::ModelsCommand,
    out: &mut dyn Write,
) -> Result<(), Error> {
    let core = Box::pin(core(loaded, env)).await?;
    let result = crate::models::run(&core, command, out).await;
    core.finish().await;
    result
}
