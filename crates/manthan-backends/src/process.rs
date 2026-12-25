//! One sidecar process: port, spawn, readiness, key check, and the records that let the next start
//! find processes left behind by a killed server.

use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use manthan_flags::Flags;
use manthan_os::process::Containment;
use tokio::process::Child;
#[cfg(unix)]
use tokio::process::Command;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::log::SidecarLog;
use crate::sidecar::Engine;
use crate::{
    Backend, BackendHealth, LlamaServerBackend, OpenAiCompatBackend, SidecarSpec, WhisperBackend,
};

/// Between `/health` polls while a model loads.
const START_POLL: Duration = Duration::from_millis(100);
/// Windows: how long a sidecar has to exit after CTRL_BREAK before its job is terminated.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Why a sidecar did not come up. Shown to admins, so without paths or addresses.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub(crate) enum StartError {
    #[error("no free port for the sidecar")]
    NoPort,
    #[error("the sidecar could not be started: {0}")]
    Spawn(std::io::ErrorKind),
    #[error("the sidecar log could not be created: {0}")]
    Log(std::io::ErrorKind),
    #[error("the sidecar exited while loading ({0}); see the sidecar log")]
    Exited(String),
    #[error("the sidecar was not ready within the startup timeout")]
    Timeout,
    #[error("llama-server answers without an API key; refusing to use it")]
    KeyNotEnforced,
    #[error("the model was unloaded while loading")]
    Cancelled,
}

/// `""` (any port) or `"lo-hi"`. The error is the text if it is neither.
pub(crate) fn parse_port_range(text: &str) -> Result<Option<(u16, u16)>, &str> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let range = text.split_once('-').and_then(|(low, high)| {
        let (low, high) = (low.trim().parse().ok()?, high.trim().parse().ok()?);
        (0 < low && low <= high).then_some((low, high))
    });
    range.ok_or(text).map(Some)
}

/// A port that is free now. If another process takes it first, llama-server exits and the load
/// fails; the key check rules out talking to that other process.
pub(crate) fn free_port(range: Option<(u16, u16)>, taken: &[u16]) -> Result<u16, StartError> {
    let free = |port| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok()?;
        Some(listener.local_addr().ok()?.port()).filter(|p| !taken.contains(p))
    };
    match range {
        None => (0..16).find_map(|_| free(0)),
        Some((low, high)) => (low..=high).filter(|p| !taken.contains(p)).find_map(free),
    }
    .ok_or(StartError::NoPort)
}

/// Finds `binary` as an absolute path. A bare name is looked up in `path`; a relative path with a
/// directory is taken from the working directory. On Windows a name without an extension also
/// matches `<name>.exe`.
pub(crate) fn resolve_binary(binary: &Path, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let runnable = |p: &Path| {
        let exe = std::env::consts::EXE_EXTENSION;
        let with_exe = (!exe.is_empty() && p.extension().is_none()).then(|| p.with_extension(exe));
        [Some(p.to_path_buf()), with_exe]
            .into_iter()
            .flatten()
            .find(|p| manthan_os::fs::is_executable(p))
            .and_then(|p| std::path::absolute(p).ok())
    };
    if binary.components().count() > 1 {
        return runnable(binary);
    }
    // A relative PATH entry would depend on the working directory (T-SIDE-07).
    std::env::split_paths(path?)
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| runnable(&dir.join(binary)))
}

pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    manthan_os::fs::create_private_dir_all(dir)
}

/// A ready process. Dropping it kills the process.
pub(crate) struct Sidecar {
    pub child: Child,
    pub backend: Arc<dyn Backend>,
    /// Windows: the Job Object that kills the process if the server dies.
    containment: Option<Containment>,
    _record: PidRecord,
}

impl Sidecar {
    /// Stops and reaps the process.
    pub(crate) async fn stop(&mut self) {
        stop(&mut self.child, self.containment.as_ref()).await;
    }
}

/// Spawns and waits until the sidecar answers and enforces its key. Whenever this fails or is
/// dropped, the process is killed.
pub(crate) async fn start(
    spec: &SidecarSpec,
    dir: &Path,
    http: &reqwest::Client,
    flags: Arc<dyn Flags>,
    startup_timeout: Duration,
    cancel: &CancellationToken,
) -> Result<Sidecar, StartError> {
    let deadline = Instant::now() + startup_timeout;
    let model = &spec.model;
    let log = SidecarLog::create(dir, &model.name, spec.api_key.clone(), flags.clone())
        .map_err(|e| StartError::Log(e.kind()))?;
    for (file, contents) in &spec.files {
        let _ = std::fs::remove_file(file);
        manthan_os::fs::write_new_private(file, contents.expose().as_bytes())
            .map_err(|e| StartError::Log(e.kind()))?;
    }
    let mut child = spec
        .command()
        .spawn()
        .map_err(|e| StartError::Spawn(e.kind()))?;
    // On Windows the job ties the process to this one; without it, a killed server would leave
    // the process running, so a failure here is only logged (Unix never fails).
    let containment = match Containment::new(&child) {
        Ok(containment) => Some(containment),
        Err(error) => {
            tracing::warn!(%error, "could not tie the sidecar to the server's lifetime");
            None
        }
    };
    if let Some(pipe) = child.stdout.take() {
        tokio::spawn(log.clone().pump(pipe));
    }
    if let Some(pipe) = child.stderr.take() {
        tokio::spawn(log.pump(pipe));
    }
    let record = PidRecord::write(dir, &model.name, child.id()).await;
    let url = format!("http://127.0.0.1:{}/", spec.port);
    let Ok(url) = url.parse::<Url>() else {
        return Err(StartError::NoPort);
    };
    let backend: Arc<dyn Backend> = match spec.engine {
        Engine::LlamaServer => Arc::new(
            LlamaServerBackend::new(url.clone(), spec.api_key.clone(), http.clone())
                .with_model(&model.name, model.settings.parallel.max(1))
                .with_max_output_tokens(model.max_output_tokens)
                .with_flags(flags),
        ),
        Engine::Whisper => {
            Arc::new(WhisperBackend::new(url.clone(), http.clone()).with_model(&model.name))
        }
        Engine::Vllm | Engine::Sglang => {
            let Ok(v1) = url.join("v1/") else {
                return Err(StartError::NoPort);
            };
            Arc::new(
                OpenAiCompatBackend::new(v1, Some(spec.api_key.clone()), http.clone())
                    .with_model(&model.name, model.settings.parallel.max(1))
                    .with_max_output_tokens(model.max_output_tokens)
                    .with_flags(flags),
            )
        }
    };

    let ready = async {
        while backend.health().await != BackendHealth::Ready {
            tokio::time::sleep(START_POLL).await;
        }
        if spec.engine == Engine::Whisper {
            // whisper-server has no key to check (config.md § Whisper sidecar).
            return Ok(());
        }
        // `/health` needs no key, so it proves nothing.
        let guarded = if spec.engine.is_gpu() {
            "v1/models"
        } else {
            "props"
        };
        let probe = http.get(format!("{url}{guarded}")).send().await;
        match probe {
            Ok(response) if response.status().as_u16() == 401 => Ok(()),
            _ => Err(StartError::KeyNotEnforced),
        }
    };
    let result = tokio::select! {
        biased;
        status = child.wait() => {
            Err(StartError::Exited(status.map_or_else(|_| "unknown".to_owned(), |s| s.to_string())))
        }
        () = cancel.cancelled() => Err(StartError::Cancelled),
        () = tokio::time::sleep_until(deadline) => Err(StartError::Timeout),
        result = ready => result,
    };
    if let Err(error) = result {
        stop(&mut child, containment.as_ref()).await;
        return Err(error);
    }
    Ok(Sidecar {
        child,
        backend,
        containment,
        _record: record,
    })
}

/// Kills and reaps. llama-server keeps no state, so it needs no time to say goodbye: SIGKILL on
/// Unix; on Windows CTRL_BREAK, then the job is terminated after [`STOP_GRACE`].
async fn stop(child: &mut Child, containment: Option<&Containment>) {
    if let Err(error) = manthan_os::process::stop(child, containment, STOP_GRACE).await {
        tracing::warn!(%error, "could not kill a sidecar");
    }
}

/// `{dir}/<model>.pid`: who we started. Removed when the process is gone; a server that was killed
/// leaves it for [`reap_orphans`].
struct PidRecord(PathBuf);

impl PidRecord {
    async fn write(dir: &Path, model: &str, pid: Option<u32>) -> Self {
        use std::io::Write;
        let path = dir.join(format!("{model}.pid"));
        let _ = std::fs::remove_file(&path);
        let Some(pid) = pid else { return Self(path) };
        if let Some((_, identity)) = process_info(pid).await {
            let mut options = std::fs::OpenOptions::new();
            let file = manthan_os::fs::open_private(options.write(true).create_new(true), &path);
            let text = format!("{pid} {}\n{identity}\n", std::process::id());
            if let Err(error) = file.and_then(|mut f| f.write_all(text.as_bytes())) {
                tracing::warn!(%error, "could not write a sidecar pid file");
            }
        }
        Self(path)
    }
}

impl Drop for PidRecord {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Parent pid, and start time plus command line: together with the pid they name one process, also
/// after the pid was reused. Windows has no `ps`, and needs no records: the Job Object kills the
/// sidecars of a server that dies, so nothing is left to reap.
#[cfg(not(unix))]
#[allow(clippy::unused_async)] // the same signature as on Unix
async fn process_info(_pid: u32) -> Option<(u32, String)> {
    None
}

/// Parent pid, and start time plus command line: together with the pid they name one process, also
/// after the pid was reused.
#[cfg(unix)]
async fn process_info(pid: u32) -> Option<(u32, String)> {
    let mut ps = Command::new("/bin/ps");
    ps.args([
        "-ww",
        "-o",
        "ppid=,lstart=,command=",
        "-p",
        &pid.to_string(),
    ])
    .env_clear()
    .env("LC_ALL", "C")
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    let output = ps.output().await.ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let (parent, identity) = text.trim().split_once(char::is_whitespace)?;
    Some((parent.parse().ok()?, identity.trim().to_owned()))
}

/// Removes the pid records an earlier Unix server may have left; on Windows the Job Object
/// already killed its sidecars.
#[cfg(not(unix))]
#[allow(clippy::unused_async)] // the same signature as on Unix
pub(crate) async fn reap_orphans(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path.extension().is_some_and(|e| e == "pid") {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Kills sidecars of an earlier server that was itself killed. Only processes that match their
/// record exactly and have lost the parent that started them.
#[cfg(unix)]
pub(crate) async fn reap_orphans(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path.extension().is_none_or(|e| e != "pid") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut parts = text.splitn(2, '\n');
        let head = parts.next().and_then(|l| l.split_once(' '));
        let ids = head.and_then(|(p, o)| Some((p.parse::<u32>().ok()?, o.parse::<u32>().ok()?)));
        let identity = parts.next().unwrap_or_default().trim();
        if let Some((pid, owner)) = ids {
            match process_info(pid).await {
                Some((parent, now)) if now == identity && parent == owner => {
                    // Its server is alive: another Manthan uses this data directory.
                    tracing::warn!(
                        pid,
                        "a sidecar of another running server uses this directory"
                    );
                    continue;
                }
                Some((_, now)) if now == identity => {
                    tracing::warn!(pid, "stopping a sidecar left behind by an earlier server");
                    let mut kill = Command::new("/bin/kill");
                    kill.args(["-KILL", &pid.to_string()])
                        .env_clear()
                        .stdin(Stdio::null());
                    if !kill.status().await.is_ok_and(|s| s.success()) {
                        tracing::error!(pid, "could not stop it");
                        continue;
                    }
                }
                _ => {}
            }
        }
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_come_from_the_range() {
        assert_eq!(parse_port_range(""), Ok(None));
        assert_eq!(parse_port_range("9000-9002"), Ok(Some((9000, 9002))));
        for bad in ["9000", "2-1", "a-b", "0-5", "1-70000"] {
            assert_eq!(parse_port_range(bad), Err(bad), "{bad}");
        }
        let used = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = used.local_addr().unwrap().port();
        assert_eq!(free_port(Some((port, port)), &[]), Err(StartError::NoPort));
        drop(used);
        assert_eq!(
            free_port(Some((port, port)), &[port]),
            Err(StartError::NoPort)
        );
        assert!(free_port(None, &[]).unwrap() > 0);
    }

    #[cfg(unix)]
    #[test]
    fn the_binary_becomes_absolute() {
        let find = |binary: &str, path: &str| resolve_binary(binary.as_ref(), Some(path.as_ref()));
        assert_eq!(find("sh", "relative:/nowhere:/bin"), Some("/bin/sh".into()));
        assert_eq!(find("sh", "/nowhere"), None);
        assert_eq!(find("/bin/sh", ""), Some("/bin/sh".into()));
        assert_eq!(find("/etc/hosts", ""), None, "not executable");
    }

    #[cfg(windows)]
    #[test]
    fn the_binary_becomes_absolute() {
        let exe = std::env::current_exe().unwrap();
        let (dir, name) = (exe.parent().unwrap(), exe.file_stem().unwrap());
        let path = std::env::join_paths(["relative".as_ref(), dir]).unwrap();
        assert_eq!(
            resolve_binary(name.as_ref(), Some(&path)),
            Some(exe.clone())
        );
        assert_eq!(resolve_binary(exe.as_ref(), None), Some(exe.clone()));
        let data = dir.join("not-a-program.txt");
        std::fs::write(&data, "x").unwrap();
        assert_eq!(resolve_binary(&data, None), None, "not executable");
        let _ = std::fs::remove_file(data);
    }

    /// A process whose parent is gone is killed; one that does not match its record is not.
    #[cfg(unix)]
    #[tokio::test]
    async fn orphans_of_a_killed_server_are_reaped() {
        let tmp = tempfile::tempdir().unwrap();
        // The shell exits at once, so `sleep` is orphaned.
        let script = "/bin/sleep 300 >/dev/null 2>&1 & echo $!";
        let orphan = || async {
            let output = Command::new("/bin/sh")
                .args(["-c", script])
                .output()
                .await
                .unwrap();
            let pid = String::from_utf8(output.stdout).unwrap();
            pid.trim().parse::<u32>().unwrap()
        };
        let (pid, other) = (orphan().await, orphan().await);
        let mut child = Command::new("/bin/sleep")
            .arg("300")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let own = child.id().unwrap();
        let record = |name: &str, pid: u32, owner: u32, identity: &str| {
            let text = format!("{pid} {owner}\n{identity}\n");
            std::fs::write(tmp.path().join(format!("{name}.pid")), text).unwrap();
        };
        let dead = 999_999;
        record("a", pid, dead, &process_info(pid).await.unwrap().1);
        record("b", other, dead, "Mon Jan  1 00:00:00 2001 /bin/sleep 300");
        record(
            "c",
            own,
            std::process::id(),
            &process_info(own).await.unwrap().1,
        );
        std::fs::write(tmp.path().join("d.pid"), "nonsense").unwrap();
        reap_orphans(tmp.path()).await;

        for _ in 0..100 {
            if process_info(pid).await.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(process_info(pid).await.is_none(), "orphan is gone");
        assert!(
            process_info(other).await.is_some(),
            "identity differs: untouched"
        );
        assert!(
            child.try_wait().unwrap().is_none(),
            "its server is alive: untouched"
        );
        let left: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        Command::new("/bin/kill")
            .arg(other.to_string())
            .status()
            .await
            .unwrap();
    }
}
