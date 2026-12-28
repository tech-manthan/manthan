//! Windows: the helper starts the command in an AppContainer (one profile per project) with a
//! restricted token, inside a Job Object (`manthan_os::app_container`).
//!
//! What it enforces: the command reads and writes only what is granted to the container (the
//! writable roots and temp read-write, the working directory read-only, plus the system files
//! every app may read), and has no network unless the policy allows it fully. Routing through
//! the egress proxy needs a loopback exemption for the container, which only an administrator
//! can set; until then a proxy policy reports the sandbox as unavailable for that command, and
//! denied paths inside a granted root are not hidden.

use std::path::PathBuf;

use crate::helper::{HelperArgs, HelperMode};
use crate::policy;
use crate::{
    CommandSpec, Mechanism, NetworkAccess, ProxyHandle, Sandbox, SandboxError, SandboxMode,
    SandboxPolicy, SandboxStatus,
};

/// The AppContainer sandbox.
#[derive(Debug)]
pub struct AppContainer {
    helper: PathBuf,
}

impl AppContainer {
    /// AppContainer through `helper` (the `manthan` binary).
    #[must_use]
    pub fn new(helper: PathBuf) -> Self {
        Self { helper }
    }
}

impl Sandbox for AppContainer {
    fn mechanism(&self) -> Mechanism {
        Mechanism::AppContainer
    }

    fn status(&self) -> SandboxStatus {
        SandboxStatus::Available {
            mechanism: Mechanism::AppContainer.as_str().to_owned(),
        }
    }

    fn wrap(
        &self,
        command: CommandSpec,
        policy: &SandboxPolicy,
        _proxy: Option<&ProxyHandle>,
    ) -> Result<CommandSpec, SandboxError> {
        if policy.mode == SandboxMode::Off {
            return Ok(command);
        }
        policy::validate(policy)?;
        if matches!(policy.network, NetworkAccess::Proxy { .. }) {
            return Err(SandboxError::Unavailable(
                "the Windows sandbox cannot reach the egress proxy yet (it needs a loopback \
                 exemption for the container); allow no hosts, or run outside the sandbox"
                    .to_owned(),
            ));
        }
        let helper = HelperArgs {
            mode: HelperMode::AppContainer,
            policy: policy.clone(),
            proxy_port: None,
            bridge_socket: None,
            program: command.program.clone(),
            args: command.args.clone(),
        };
        Ok(CommandSpec {
            program: self.helper.to_string_lossy().into_owned(),
            args: helper.to_args(),
            cwd: command.cwd,
            env: command.env,
            clear_env: command.clear_env,
        })
    }
}

/// The helper's work on Windows.
pub fn run_helper(args: &HelperArgs) -> Result<i32, String> {
    if args.mode != HelperMode::AppContainer {
        return Err("only the AppContainer helper runs on Windows".to_owned());
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut grants: Vec<(PathBuf, bool)> = policy::effective_writable(&args.policy)
        .into_iter()
        .map(|r| (r, true))
        .collect();
    if args.policy.allow_temp {
        grants.push((policy::temp_dir(), true));
    }
    if !grants.iter().any(|(p, _)| cwd.starts_with(p)) {
        grants.push((cwd.clone(), false));
    }
    let project = grants.first().map_or(cwd.clone(), |(p, _)| p.clone());
    let run = manthan_os::app_container::AppContainerRun {
        name: manthan_os::app_container::container_name(&project),
        grants,
        network: matches!(args.policy.network, NetworkAccess::Full),
        program: args.program.clone(),
        args: args.args.clone(),
    };
    manthan_os::app_container::run(&run).map_err(|e| e.to_string())
}
