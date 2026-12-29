//! Linux: Landlock and seccomp, applied by the helper to itself before it runs the command.
//!
//! What Landlock enforces: reads everywhere except the denied paths (their parent directories
//! may still be listed), writes only to the writable roots, temp and the terminal devices,
//! and, with the proxy, TCP connections only to the proxy's port (Landlock network rules need
//! Linux 6.7; older kernels cannot use the proxy policy). Signals to processes outside the
//! sandbox are refused where the kernel supports it (Linux 6.12). Landlock cannot carve an
//! exception out of a writable root, so the protected entries inside the project are enforced
//! by bubblewrap and Seatbelt only. The seccomp filter refuses the calls in
//! [`crate::linux_rules::refusals`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use landlock::{
    ABI, Access, AccessFs, AccessNet, BitFlags, CompatLevel, Compatible, NetPort, PathBeneath,
    PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch,
};

use crate::helper::{HelperArgs, HelperMode, exit_code};
use crate::linux_rules::{
    self, Arch, CLONE3, LANDLOCK_MIN_KERNEL, ReadGrants, SeccompNetwork, kernel_version, list_dir,
    read_grants,
};
use crate::policy;
use crate::{
    CommandSpec, Mechanism, NetworkAccess, ProxyHandle, Sandbox, SandboxError, SandboxMode,
    SandboxPolicy, SandboxStatus,
};

/// The file-system rights this code was written and tested against.
const FS_ABI: ABI = ABI::V5;

const EPERM: u32 = 1;
const ENOSYS: u32 = 38;

/// What the kernel supports.
#[derive(Debug, Clone)]
struct Probe {
    status: SandboxStatus,
    tcp_rules: bool,
}

/// Landlock + seccomp through the helper.
#[derive(Debug)]
pub struct Landlock {
    helper: PathBuf,
    probe: OnceLock<Probe>,
}

impl Landlock {
    /// Landlock that re-runs `helper` (the `manthan` binary).
    #[must_use]
    pub fn new(helper: PathBuf) -> Self {
        Self {
            helper,
            probe: OnceLock::new(),
        }
    }

    fn probe(&self) -> &Probe {
        self.probe.get_or_init(probe)
    }

    /// Whether the kernel can limit TCP to one port (Landlock network rules).
    pub fn tcp_rules(&self) -> bool {
        self.probe().tcp_rules
    }
}

fn probe() -> Probe {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let unavailable = |reason: String| Probe {
        status: SandboxStatus::Unavailable { reason },
        tcp_rules: false,
    };
    match kernel_version(&release) {
        Some(v) if v < LANDLOCK_MIN_KERNEL => {
            return unavailable(format!(
                "Linux {} is older than 5.13, which Landlock needs; install bubblewrap instead",
                release.trim()
            ));
        }
        None => return unavailable("cannot read the kernel version".to_owned()),
        Some(_) => {}
    }
    let fs = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(ABI::V1))
        .and_then(Ruleset::create);
    if let Err(e) = fs {
        return unavailable(format!(
            "Landlock is not enabled in this kernel ({e}); add `landlock` to the `lsm=` boot \
             parameter or install bubblewrap"
        ));
    }
    let tcp_rules = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessNet::from_all(ABI::V4))
        .and_then(Ruleset::create)
        .is_ok();
    Probe {
        status: SandboxStatus::Available {
            mechanism: Mechanism::Landlock.as_str().to_owned(),
        },
        tcp_rules,
    }
}

impl Sandbox for Landlock {
    fn mechanism(&self) -> Mechanism {
        Mechanism::Landlock
    }

    fn status(&self) -> SandboxStatus {
        self.probe().status.clone()
    }

    fn wrap(
        &self,
        command: CommandSpec,
        policy: &SandboxPolicy,
        proxy: Option<&ProxyHandle>,
    ) -> Result<CommandSpec, SandboxError> {
        if policy.mode == SandboxMode::Off {
            return Ok(command);
        }
        let p = self.probe();
        if let SandboxStatus::Unavailable { reason } = &p.status {
            return Err(SandboxError::Unavailable(reason.clone()));
        }
        policy::validate(policy)?;
        let proxy_port = match &policy.network {
            NetworkAccess::Proxy { .. } => {
                if !p.tcp_rules {
                    return Err(SandboxError::Unavailable(
                        "this kernel's Landlock cannot limit connections to the proxy port \
                         (needs Linux 6.7); install bubblewrap, or allow no hosts"
                            .to_owned(),
                    ));
                }
                Some(
                    proxy
                        .ok_or_else(|| {
                            SandboxError::Policy(
                                "network through the proxy needs a running egress proxy".to_owned(),
                            )
                        })?
                        .port,
                )
            }
            _ => None,
        };
        let helper = HelperArgs {
            mode: HelperMode::Landlock,
            policy: policy.clone(),
            proxy_port,
            bridge_socket: None,
            program: command.program.clone(),
            args: command.args.clone(),
        };
        let mut env = command.env.clone();
        crate::add_network_env(&mut env, policy, proxy);
        Ok(CommandSpec {
            program: self.helper.to_string_lossy().into_owned(),
            args: helper.to_args(),
            cwd: command.cwd,
            env,
            clear_env: command.clear_env,
        })
    }
}

/// The seccomp network level for a policy.
fn seccomp_network(policy: &SandboxPolicy) -> SeccompNetwork {
    match policy.network {
        NetworkAccess::Full => SeccompNetwork::Full,
        NetworkAccess::Proxy { .. } => SeccompNetwork::TcpOnly,
        _ => SeccompNetwork::None,
    }
}

/// The helper's work on Linux.
pub fn run_helper(args: &HelperArgs) -> Result<i32, String> {
    match args.mode {
        HelperMode::Landlock => {
            apply_landlock(&args.policy, args.proxy_port)?;
            apply_seccomp(seccomp_network(&args.policy))?;
            Err(exec(args))
        }
        HelperMode::Seccomp => {
            // Inside bubblewrap the network namespace is new: the bridge needs IP sockets on
            // loopback only, which is all that namespace has.
            let network = match (&args.bridge_socket, seccomp_network(&args.policy)) {
                (Some(_), _) => SeccompNetwork::TcpOnly,
                (None, n) => n,
            };
            apply_seccomp(network)?;
            match (&args.bridge_socket, args.proxy_port) {
                (Some(socket), Some(port)) => {
                    start_bridge(port, socket)?;
                    let status = std::process::Command::new(&args.program)
                        .args(&args.args)
                        .status()
                        .map_err(|e| format!("cannot run {}: {e}", args.program))?;
                    Ok(exit_code(status))
                }
                _ => Err(exec(args)),
            }
        }
        HelperMode::AppContainer => Err("AppContainer exists only on Windows".to_owned()),
    }
}

/// Replaces this process with the command; returns only on failure.
fn exec(args: &HelperArgs) -> String {
    use std::os::unix::process::CommandExt as _;
    let e = std::process::Command::new(&args.program)
        .args(&args.args)
        .exec();
    format!("cannot run {}: {e}", args.program)
}

fn add(
    created: landlock::RulesetCreated,
    path: &Path,
    access: BitFlags<AccessFs>,
) -> Result<landlock::RulesetCreated, String> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(created);
    };
    let access = if meta.is_dir() {
        access
    } else {
        access & AccessFs::from_file(FS_ABI)
    };
    if access.is_empty() {
        return Ok(created);
    }
    let Ok(fd) = PathFd::new(path) else {
        return Ok(created);
    };
    created
        .add_rule(PathBeneath::new(fd, access))
        .map_err(|e| format!("Landlock rule for {}: {e}", path.display()))
}

/// Applies the Landlock ruleset for `policy` to this process.
fn apply_landlock(policy: &SandboxPolicy, proxy_port: Option<u16>) -> Result<(), String> {
    let read = AccessFs::from_read(FS_ABI);
    let write = AccessFs::from_write(FS_ABI);
    let mut ruleset = Ruleset::default()
        .handle_access(AccessFs::from_all(FS_ABI))
        .map_err(|e| e.to_string())?;
    if !matches!(policy.network, NetworkAccess::Full) {
        // TCP connect and bind are handled (so refused unless a rule allows them) when the
        // kernel can; without network rules seccomp already refuses IP sockets for `none`.
        let level = if proxy_port.is_some() {
            CompatLevel::HardRequirement
        } else {
            CompatLevel::BestEffort
        };
        ruleset = ruleset
            .set_compatibility(level)
            .handle_access(AccessNet::from_all(ABI::V4))
            .map_err(|e| e.to_string())?
            .set_compatibility(CompatLevel::BestEffort);
    }
    ruleset = ruleset
        .scope(Scope::from_all(ABI::V6))
        .map_err(|e| e.to_string())?;
    let mut created = ruleset.create().map_err(|e| e.to_string())?;

    let deny: Vec<PathBuf> = policy
        .deny_read
        .iter()
        .map(|d| policy::real_path(d))
        .collect();
    let ReadGrants { full, list_only } = read_grants(&deny, list_dir);
    for p in &full {
        created = add(created, p, read)?;
    }
    for p in &list_only {
        created = add(created, p, BitFlags::from(AccessFs::ReadDir))?;
    }
    for root in policy::effective_writable(policy) {
        created = add(created, &root, write)?;
    }
    if policy.allow_temp {
        created = add(created, &policy::temp_dir(), write)?;
    }
    for dev in [
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/tty",
        "/dev/ptmx",
    ] {
        created = add(created, Path::new(dev), write)?;
    }
    for dir in ["/dev/pts", "/dev/shm"] {
        created = add(created, Path::new(dir), write)?;
    }
    if let Some(port) = proxy_port {
        created = created
            .add_rule(NetPort::new(port, AccessNet::ConnectTcp))
            .map_err(|e| e.to_string())?;
    }
    let status = created.restrict_self().map_err(|e| e.to_string())?;
    if status.ruleset == RulesetStatus::NotEnforced {
        return Err("Landlock is not enforced by this kernel".to_owned());
    }
    Ok(())
}

fn target_arch() -> Result<(Arch, TargetArch), String> {
    if cfg!(target_arch = "x86_64") {
        Ok((Arch::X86_64, TargetArch::x86_64))
    } else if cfg!(target_arch = "aarch64") {
        Ok((Arch::Aarch64, TargetArch::aarch64))
    } else {
        Err("the seccomp filter supports x86-64 and 64-bit Arm only".to_owned())
    }
}

fn condition(c: &linux_rules::ArgCheck) -> Result<SeccompCondition, String> {
    let op = if c.not_equal {
        SeccompCmpOp::Ne
    } else if c.mask == u64::MAX {
        SeccompCmpOp::Eq
    } else {
        SeccompCmpOp::MaskedEq(c.mask)
    };
    SeccompCondition::new(c.index, SeccompCmpArgLen::Dword, op, c.value)
        .map_err(|e| format!("{e:?}"))
}

fn install(
    rules: BTreeMap<i64, Vec<SeccompRule>>,
    errno: u32,
    arch: TargetArch,
) -> Result<(), String> {
    let filter = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(errno),
        arch,
    )
    .map_err(|e| format!("{e:?}"))?;
    let program: BpfProgram = filter.try_into().map_err(|e| format!("{e:?}"))?;
    seccompiler::apply_filter(&program).map_err(|e| format!("{e:?}"))
}

/// Applies the seccomp filters to this thread (inherited by everything it starts).
fn apply_seccomp(network: SeccompNetwork) -> Result<(), String> {
    let (arch, target) = target_arch()?;
    let mut rules = BTreeMap::new();
    for r in linux_rules::refusals(arch, network) {
        let mut out = Vec::new();
        for checks in &r.rules {
            let conds = checks
                .iter()
                .map(condition)
                .collect::<Result<Vec<_>, _>>()?;
            out.push(SeccompRule::new(conds).map_err(|e| format!("{e:?}"))?);
        }
        rules.insert(r.nr, out);
    }
    install(rules, EPERM, target)?;
    install(BTreeMap::from([(CLONE3, Vec::new())]), ENOSYS, target)
}

/// Forwards connections to `127.0.0.1:port` to the Unix socket, on background threads.
fn start_bridge(port: u16, socket: &Path) -> Result<(), String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port} for the proxy: {e}"))?;
    let socket = socket.to_path_buf();
    std::thread::Builder::new()
        .name("manthan-proxy-bridge".to_owned())
        .spawn(move || {
            for conn in listener.incoming() {
                let Ok(tcp) = conn else { continue };
                let socket = socket.clone();
                let _ = std::thread::Builder::new()
                    .name("manthan-proxy-conn".to_owned())
                    .spawn(move || bridge_one(tcp, &socket));
            }
        })
        .map_err(|e| format!("cannot start the proxy bridge: {e}"))?;
    Ok(())
}

fn bridge_one(tcp: std::net::TcpStream, socket: &Path) {
    let Ok(unix) = std::os::unix::net::UnixStream::connect(socket) else {
        return;
    };
    let (Ok(mut tcp_r), Ok(mut unix_w)) = (tcp.try_clone(), unix.try_clone()) else {
        return;
    };
    let up = std::thread::spawn(move || {
        let _ = std::io::copy(&mut tcp_r, &mut unix_w);
        let _ = unix_w.shutdown(std::net::Shutdown::Write);
    });
    let (mut unix_r, mut tcp_w) = (unix, tcp);
    let _ = std::io::copy(&mut unix_r, &mut tcp_w);
    let _ = tcp_w.shutdown(std::net::Shutdown::Write);
    let _ = up.join();
}
