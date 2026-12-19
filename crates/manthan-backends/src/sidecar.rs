use std::path::PathBuf;

use manthan_config::Secret;
use manthan_db::ModelRow;

/// Everything needed to spawn one llama-server, as in `docs/specs/config.md` § Sidecar hardening.
/// Workstream 1.D adds `command()`, the only way to build the child process.
#[derive(Clone, Debug)]
pub struct SidecarSpec {
    /// The model to serve.
    pub model: ModelRow,
    /// Absolute, resolved before the spawn: `PATH` is not passed to the child.
    pub binary: PathBuf,
    /// Port on 127.0.0.1.
    pub port: u16,
    /// 32 fresh random bytes per spawn. Passed only in the environment variable `LLAMA_API_KEY`,
    /// never on argv or in a file.
    pub api_key: Secret<String>,
    /// The fixed arguments, then the validated `extra_args`.
    pub args: Vec<String>,
    /// The complete child environment, applied after `env_clear()`.
    pub env: Vec<(String, Secret<String>)>,
}

/// Rejects reserved llama-server flags (short, long and `--flag=value` forms), returning the
/// offending arguments.
///
/// The deny-list is workstream 1.D. Until then this fails closed: every argument is refused.
pub fn validate_extra_args(args: &[String]) -> Result<(), Vec<String>> {
    refuse_all(args)
}

/// Rejects `LLAMA_*` and `MANTHAN_*` names, returning the offending ones.
///
/// The check is workstream 1.D. Until then this fails closed: every name is refused.
pub fn validate_env_passthrough(names: &[String]) -> Result<(), Vec<String>> {
    refuse_all(names)
}

fn refuse_all(items: &[String]) -> Result<(), Vec<String>> {
    if items.is_empty() {
        Ok(())
    } else {
        Err(items.to_vec())
    }
}
