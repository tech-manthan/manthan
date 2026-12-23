//! The `manthan-server` binary: serve, migrate, admin, flags, doctor.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser as _;
use manthan_server::boot::Error;
use manthan_server::cli::{Cli, Command, ConfigCommand};
use manthan_server::{commands, load, overrides, serve};
use manthan_telemetry::Telemetry;

fn main() -> ExitCode {
    let cli = Cli::parse();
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
        Command::Serve(args) => {
            let cli = overrides(
                args.bind,
                args.public_url,
                args.db.database_url,
                args.log_format
                    .map(manthan_server::cli::LogFormatArg::as_str),
            );
            let (loaded, env) = load(path, cli)?;
            // First of all (row 61 a); the level becomes the flag `ops.log_level` once flags load.
            let telemetry = Arc::new(Telemetry::init(&loaded.config.telemetry, "info")?);
            let running = serve::start(loaded, env, Some(telemetry.clone())).await;
            let running = match running {
                Ok(running) => running,
                Err(error) => {
                    tracing::error!(%error, "startup failed");
                    telemetry.shutdown(Duration::from_secs(2)).await;
                    return Err(error);
                }
            };
            serve::signal().await?;
            running.shutdown().await;
            telemetry.shutdown(Duration::from_secs(5)).await;
            Ok(())
        }
        Command::Migrate(db) => {
            let (loaded, _) = load(path, overrides(None, None, db.database_url, None))?;
            commands::migrate(&loaded, &mut out).await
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
            commands::admin(loaded, env, command, &mut stdin, &mut out).await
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
