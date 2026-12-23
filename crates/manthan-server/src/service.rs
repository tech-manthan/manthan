//! `manthan-server service run`: `serve` under the Windows Service Control Manager (request 78).
//!
//! The SCM starts the process, which hands its main thread to the service dispatcher. The
//! dispatcher calls [`service_main`] on another thread; that registers a control handler,
//! reports *start pending*, builds the runtime and runs [`crate::serve::serve_until`]. Once the
//! server listens it reports *running* (accepting stop and shutdown). A stop or shutdown control
//! reports *stop pending* with a wait hint of the longest graceful shutdown, then streams drain
//! and sidecars stop exactly as after Ctrl-C, and the service reports *stopped* with exit code 0,
//! or 1 if serving failed (the SCM's recovery actions then restart it).
//!
//! Off Windows `run` only returns an error.

use crate::boot::Error;
use crate::cli::ServiceRunArgs;

/// Runs as the service named `args.name`; returns when the service has stopped.
///
/// # Errors
/// Not on Windows; not started by the SCM; or serving failed.
pub fn run(config: Option<std::path::PathBuf>, args: ServiceRunArgs) -> Result<(), Error> {
    #[cfg(windows)]
    {
        imp::run(config, args)
    }
    #[cfg(not(windows))]
    {
        let _ = (config, args);
        Err(crate::boot::fail(
            "`service run` is for the Windows Service Control Manager; use `serve` (with launchd \
             or systemd: deploy/macos, deploy/linux)",
        ))
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::{Mutex, PoisonError};
    use std::time::Duration;

    use tokio_util::sync::CancellationToken;
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{
        self, ServiceControlHandlerResult, ServiceStatusHandle,
    };
    use windows_service::{define_windows_service, service_dispatcher};

    use crate::boot::{Error, fail};
    use crate::cli::ServiceRunArgs;
    use crate::serve::{Lifecycle, LogTo, serve_until};

    /// What `run` hands to `service_main`, which the dispatcher calls without arguments of ours.
    static LAUNCH: Mutex<Option<(Option<PathBuf>, ServiceRunArgs)>> = Mutex::new(None);
    /// How serving ended, for `run` to return.
    static OUTCOME: Mutex<Option<Result<(), String>>> = Mutex::new(None);

    define_windows_service!(ffi_service_main, service_main);

    pub(super) fn run(config: Option<PathBuf>, args: ServiceRunArgs) -> Result<(), Error> {
        let name = args.name.clone();
        *LAUNCH.lock().unwrap_or_else(PoisonError::into_inner) = Some((config, args));
        service_dispatcher::start(&name, ffi_service_main).map_err(|e| {
            fail(format!(
                "not started by the Service Control Manager ({e}); register the service with \
                 deploy/windows/install.ps1, or run `serve`"
            ))
        })?;
        let outcome = OUTCOME
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        outcome.unwrap_or(Ok(())).map_err(fail)
    }

    fn service_main(_arguments: Vec<OsString>) {
        let outcome = serve_as_service().map_err(|e| e.to_string());
        *OUTCOME.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
    }

    /// Reports states to the SCM.
    struct Scm(ServiceStatusHandle);

    impl Scm {
        fn set(&self, state: ServiceState, wait_hint: Duration, exit: u32) {
            let controls_accepted = if state == ServiceState::Running {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
            } else {
                ServiceControlAccept::empty()
            };
            let status = ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted,
                exit_code: ServiceExitCode::Win32(exit),
                checkpoint: 0,
                wait_hint,
                process_id: None,
            };
            if let Err(error) = self.0.set_service_status(status) {
                tracing::warn!(%error, "could not report the service status");
            }
        }
    }

    impl Lifecycle for Scm {
        fn ready(&self, _stop_within: Duration) {
            tracing::info!("service running");
            self.set(ServiceState::Running, Duration::ZERO, 0);
        }

        fn stopping(&self, stop_within: Duration) {
            tracing::info!("service stop requested");
            self.set(ServiceState::StopPending, stop_within, 0);
        }
    }

    fn serve_as_service() -> Result<(), Error> {
        let (config, args) = LAUNCH
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or_else(|| fail("the service was started twice"))?;
        let stop = CancellationToken::new();
        let on_control = stop.clone();
        let handler = move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
                on_control.cancel();
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        };
        let scm = Scm(service_control_handler::register(&args.name, handler)?);
        // Migrations and models may take a while before the server listens.
        scm.set(ServiceState::StartPending, Duration::from_secs(120), 0);
        let moved = args.work_dir.as_ref().map_or(Ok(()), |dir| {
            std::env::set_current_dir(dir)
                .map_err(|e| fail(format!("--work-dir {}: {e}", dir.display())))
        });
        let served = moved
            .and_then(|()| {
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .map_err(Error::from)
            })
            .and_then(|runtime| {
                runtime.block_on(Box::pin(serve_until(
                    config,
                    args.serve,
                    LogTo::File(args.log_file),
                    async move {
                        stop.cancelled().await;
                        Ok(())
                    },
                    &scm,
                )))
            });
        if let Err(error) = &served {
            tracing::error!(%error, "the service stopped with an error");
        }
        scm.set(
            ServiceState::Stopped,
            Duration::ZERO,
            u32::from(served.is_err()),
        );
        served
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use crate::cli::{Cli, Command, ServiceCommand};

    #[test]
    fn service_run_parses_and_is_refused_off_windows() {
        let cli = Cli::parse_from([
            "manthan-server",
            "--config",
            "m.toml",
            "service",
            "run",
            "--log-file",
            "logs/m.log",
            "--bind",
            "127.0.0.1:9",
        ]);
        let Command::Service(ServiceCommand::Run(args)) = cli.command else {
            panic!("not service run");
        };
        assert_eq!(args.name, "ManthanServer");
        assert_eq!(args.serve.bind.as_deref(), Some("127.0.0.1:9"));
        assert_eq!(args.log_file, Some("logs/m.log".into()));
        #[cfg(not(windows))]
        {
            let error = super::run(cli.config, args).unwrap_err().to_string();
            assert!(error.contains("use `serve`"), "{error}");
        }
    }
}
