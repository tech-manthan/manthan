//! The `manthan-server` binary: serve, service, migrate, db, admin, flags, doctor.

use std::process::ExitCode;

use clap::Parser as _;
use manthan_server::boot::Error;
use manthan_server::cli::{Cli, Command, ConfigCommand, DbCommand, DocsCommand, ServiceCommand};
use manthan_server::{commands, load, overrides, serve};
use manthan_telemetry::Telemetry;

fn main() -> ExitCode {
    let cli = Cli::parse();
    // The Service Control Manager needs this thread; the service builds its own runtime.
    if let Command::Service(ServiceCommand::Run(args)) = cli.command {
        return match manthan_server::service::run(cli.config, args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("manthan-server: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("manthan-server: cannot start the runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(cli)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("manthan-server: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), Error> {
    let mut out = std::io::stdout();
    let path = cli.config;
    match cli.command {
        Command::Version => commands::version(&mut out),
        Command::Docs(DocsCommand::Gen { dir, check }) => {
            manthan_server::docs_gen::run(&dir, check, &mut out)
        }
        Command::Serve(args) => {
            Box::pin(serve::serve_until(
                path,
                args,
                serve::LogTo::Stderr,
                serve::signal(),
                &(),
            ))
            .await
        }
        Command::Service(ServiceCommand::Run(_)) => Err(manthan_server::boot::fail(
            "`service run` is started by the Service Control Manager before the runtime",
        )),
        Command::Migrate(db) => {
            let (loaded, _) = load(path, overrides(None, None, db.database_url, None))?;
            commands::migrate(&loaded, &mut out).await
        }
        Command::Db(DbCommand::Copy(args)) => {
            // The configured database is the default source.
            let configured = if args.from.is_none() && args.from_file.is_none() {
                let (loaded, _) = load(path, overrides(None, None, None, None))?;
                Some(loaded.config.database.url)
            } else {
                None
            };
            commands::db_copy(&args, configured, &mut out).await
        }
        Command::Doctor(args) => {
            let database_url = args.db.database_url.clone();
            let (loaded, env) = load(path, overrides(None, None, database_url, None))?;
            let options = manthan_server::doctor::DoctorOptions::from_args(&args, &env)?;
            manthan_server::doctor::doctor(&loaded, &env, &options, &mut out).await
        }
        Command::Config(ConfigCommand::Show) => {
            let (loaded, _) = load(path, overrides(None, None, None, None))?;
            commands::config_show(&loaded, &mut out)
        }
        Command::Admin(command) => {
            let (loaded, env) = load(path, overrides(None, None, None, None))?;
            let _telemetry = Telemetry::init(&loaded.config.telemetry, "warn")?;
            let mut stdin = std::io::stdin().lock();
            Box::pin(commands::admin(loaded, env, command, &mut stdin, &mut out)).await
        }
        Command::Models(command) => {
            let (loaded, env) = load(path, overrides(None, None, None, None))?;
            let _telemetry = Telemetry::init(&loaded.config.telemetry, "warn")?;
            commands::catalog(loaded, env, command, &mut out).await
        }
        Command::Flags(command) => {
            let (loaded, env) = load(path, overrides(None, None, None, None))?;
            let _telemetry = Telemetry::init(&loaded.config.telemetry, "warn")?;
            commands::flags(loaded, env, command, &mut out).await
        }
    }
}
