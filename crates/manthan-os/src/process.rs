//! Child processes that must not outlive the server, and that the terminal's Ctrl-C does not
//! reach (the server drains first, then stops them).
//!
//! - [`isolate`] gives the child its own process group: `setpgid` on Unix,
//!   `CREATE_NEW_PROCESS_GROUP` on Windows.
//! - [`Containment`] ties the child's life to the server's: on Windows a Job Object with
//!   `KILL_ON_JOB_CLOSE`, so the child dies even when the server is killed; on Unix nothing (the
//!   caller keeps pid records and reaps orphans at the next start).
//! - [`stop`] ends the child: `SIGKILL` on Unix (llama-server keeps no state); on Windows
//!   CTRL_BREAK first, then, after `grace`, the job is terminated.

use std::io;
use std::time::Duration;

use tokio::process::{Child, Command};

/// Starts the child in its own process group.
pub fn isolate(command: &mut Command) {
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP);
    #[cfg(not(any(unix, windows)))]
    let _ = command;
}

/// Keeps a child inside the server's lifetime. Hold it as long as the child; dropping it on
/// Windows kills the child (and anything it started).
#[derive(Debug)]
pub struct Containment {
    #[cfg(windows)]
    job: crate::windows::job::Job,
}

impl Containment {
    /// Contains a just-spawned child.
    ///
    /// # Errors
    /// Windows: the Job Object cannot be created or the child cannot join it (the child has
    /// exited already, or the server itself runs in a job that forbids it).
    pub fn new(child: &Child) -> io::Result<Self> {
        #[cfg(windows)]
        {
            let job = crate::windows::job::Job::new()?;
            let handle = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("the child has exited"))?;
            job.assign(handle)?;
            Ok(Self { job })
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            Ok(Self {})
        }
    }
}

/// Stops `child` and reaps it. See the module docs for what each OS does; `grace` is used only
/// on Windows.
///
/// # Errors
/// The child could not be killed.
pub async fn stop(
    child: &mut Child,
    containment: Option<&Containment>,
    grace: Duration,
) -> io::Result<()> {
    #[cfg(windows)]
    {
        let asked = child.id().is_some_and(crate::windows::job::ctrl_break);
        if asked && tokio::time::timeout(grace, child.wait()).await.is_ok() {
            return Ok(());
        }
        if let Some(containment) = containment {
            containment.job.terminate();
        }
    }
    #[cfg(not(windows))]
    let _ = (containment, grace);
    child.kill().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleeper() -> Command {
        #[cfg(unix)]
        {
            let mut command = Command::new("/bin/sleep");
            command.arg("300");
            command
        }
        #[cfg(windows)]
        {
            let mut command = Command::new("powershell.exe");
            command.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 300"]);
            command
        }
    }

    #[tokio::test]
    async fn a_contained_child_is_stopped() {
        let mut command = sleeper();
        isolate(&mut command);
        command.kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let containment = Containment::new(&child).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        stop(&mut child, Some(&containment), Duration::from_millis(200))
            .await
            .unwrap();
        assert!(child.try_wait().unwrap().is_some(), "reaped");
    }

    /// Windows: closing the job kills the child, which is what happens when the server dies.
    #[cfg(windows)]
    #[tokio::test]
    async fn dropping_the_containment_kills_the_child() {
        let mut command = sleeper();
        isolate(&mut command);
        let mut child = command.spawn().unwrap();
        drop(Containment::new(&child).unwrap());
        let status = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
        assert!(status.is_ok_and(|s| s.is_ok()), "the job killed it");
    }
}
