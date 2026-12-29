//! Starting a stdio server ourselves: the command goes through the session's sandbox when
//! one is set, runs in its own process group, and the whole group is killed on close.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;

use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::McpError;

/// A program to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpec {
    /// Program.
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Working directory.
    pub cwd: PathBuf,
    /// Environment added to (or, with `clear_env`, replacing) the agent's.
    pub env: BTreeMap<String, String>,
    /// Start from an empty environment.
    pub clear_env: bool,
}

/// Puts a command inside the OS sandbox (core implements it over the session's sandbox).
pub trait ProcessWrapper: Send + Sync + 'static {
    /// The command to run instead. `Err` says why it cannot be confined.
    fn wrap(&self, spec: ProcessSpec) -> Result<ProcessSpec, String>;
}

/// A running server process.
pub struct ServerProcess {
    child: Mutex<Option<Child>>,
    #[cfg(windows)]
    containment: Option<manthan_os::process::Containment>,
}

impl std::fmt::Debug for ServerProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerProcess").finish_non_exhaustive()
    }
}

/// Starts `spec` (wrapped by `wrapper` when given) with piped stdin and stdout. Its stderr
/// lines go to the log at debug level, tagged with `server`.
pub fn start(
    server: &str,
    spec: ProcessSpec,
    wrapper: Option<&dyn ProcessWrapper>,
) -> Result<(ServerProcess, ChildStdout, ChildStdin), McpError> {
    let fail = |message: String| McpError::Connect {
        server: server.to_owned(),
        message,
    };
    let spec = match wrapper {
        Some(w) => w
            .wrap(spec)
            .map_err(|e| fail(format!("could not put the server in the sandbox: {e}")))?,
        None => spec,
    };
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if spec.clear_env {
        command.env_clear();
    }
    command.envs(&spec.env);
    manthan_os::process::isolate(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| fail(format!("could not start {}: {e}", spec.program)))?;
    let (Some(stdout), Some(stdin)) = (child.stdout.take(), child.stdin.take()) else {
        return Err(fail("the server's pipes are missing".to_owned()));
    };
    if let Some(stderr) = child.stderr.take() {
        let name = server.to_owned();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(server = %name, "{line}");
            }
        });
    }
    #[cfg(windows)]
    let containment = manthan_os::process::Containment::new(&child).ok();
    Ok((
        ServerProcess {
            child: Mutex::new(Some(child)),
            #[cfg(windows)]
            containment,
        },
        stdout,
        stdin,
    ))
}

impl ServerProcess {
    /// The process id, while it runs.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(Child::id)
    }

    /// Kills the process and everything it started (its process group), then reaps it.
    pub async fn kill(&self) {
        let child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(mut child) = child else { return };
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            // The child leads its own group (`isolate`): `kill -KILL -<pgid>` ends the tree.
            let _ = tokio::process::Command::new("kill")
                .arg("-KILL")
                .arg(format!("-{pid}"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        #[cfg(windows)]
        let _ = manthan_os::process::stop(
            &mut child,
            self.containment.as_ref(),
            std::time::Duration::from_millis(500),
        )
        .await;
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly
mod tests {
    use super::*;

    struct Prefix;
    impl ProcessWrapper for Prefix {
        fn wrap(&self, spec: ProcessSpec) -> Result<ProcessSpec, String> {
            let mut args = vec![
                "-c".to_owned(),
                format!("{} \"$@\"", spec.program),
                "sh".to_owned(),
            ];
            args.extend(spec.args);
            Ok(ProcessSpec {
                program: "sh".to_owned(),
                args,
                ..spec
            })
        }
    }

    struct Refuse;
    impl ProcessWrapper for Refuse {
        fn wrap(&self, _spec: ProcessSpec) -> Result<ProcessSpec, String> {
            Err("no sandbox here".to_owned())
        }
    }

    fn spec(program: &str, args: &[&str]) -> ProcessSpec {
        ProcessSpec {
            program: program.to_owned(),
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            cwd: std::env::temp_dir(),
            env: BTreeMap::from([("MCP_TEST_VAR".to_owned(), "here".to_owned())]),
            clear_env: false,
        }
    }

    #[tokio::test]
    async fn the_wrapper_runs_the_command_and_kill_ends_the_group() {
        use tokio::io::AsyncReadExt as _;
        let (process, mut stdout, stdin) =
            start("t", spec("echo", &["$MCP_TEST_VAR"]), Some(&Prefix)).unwrap();
        drop(stdin);
        let mut out = String::new();
        stdout.read_to_string(&mut out).await.unwrap();
        assert_eq!(out.trim(), "$MCP_TEST_VAR");
        process.kill().await;

        // A child that starts a grandchild: both die with the group.
        let (process, mut stdout, _stdin) =
            start("t", spec("sh", &["-c", "sleep 60 & echo $!; wait"]), None).unwrap();
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while stdout.read(&mut byte).await.unwrap() == 1 && byte[0] != b'\n' {
            line.push(byte[0]);
        }
        let grandchild: u32 = String::from_utf8(line).unwrap().trim().parse().unwrap();
        assert!(process.id().is_some());
        process.kill().await;
        assert!(process.id().is_none());
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let alive = std::process::Command::new("kill")
            .args(["-0", &grandchild.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "the grandchild survived");
    }

    #[test]
    fn start_errors_say_why() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let err = start("t", spec("/no/such/program", &[]), None).unwrap_err();
            assert!(
                err.to_string().contains("could not start /no/such/program"),
                "{err}"
            );
            let err = start("t", spec("echo", &[]), Some(&Refuse)).unwrap_err();
            assert!(
                err.to_string().contains("sandbox: no sandbox here"),
                "{err}"
            );
        });
    }
}
