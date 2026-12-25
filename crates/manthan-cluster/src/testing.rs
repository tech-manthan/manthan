//! A `valkey-server` of the tests' own: a free port, a temporary directory, no persistence,
//! stopped when dropped. For tests only: every failure panics.
#![allow(clippy::missing_panics_doc)]

use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// A running `valkey-server`.
pub struct ValkeyServer {
    child: Child,
    port: u16,
    password: Option<String>,
    _dir: tempfile::TempDir,
}

impl ValkeyServer {
    /// Starts `MANTHAN_TEST_VALKEY_SERVER` (default `valkey-server` on PATH), optionally with a
    /// password, and waits until it answers.
    pub async fn start(password: Option<&str>) -> Self {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        Self::start_on(port, password).await
    }

    /// Like [`Self::start`] on a given port (to play a restarted server).
    pub async fn start_on(port: u16, password: Option<&str>) -> Self {
        let binary =
            std::env::var("MANTHAN_TEST_VALKEY_SERVER").unwrap_or_else(|_| "valkey-server".into());
        let dir = tempfile::tempdir().unwrap();
        let mut command = Command::new(&binary);
        command
            .args(["--port", &port.to_string(), "--bind", "127.0.0.1"])
            .args(["--save", "", "--appendonly", "no"])
            .arg("--dir")
            .arg(dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(p) = password {
            command.args(["--requirepass", p]);
        }
        let child = command
            .spawn()
            .unwrap_or_else(|e| panic!("cannot start {binary} (install valkey): {e}"));
        let server = Self {
            child,
            port,
            password: password.map(str::to_owned),
            _dir: dir,
        };
        for _ in 0..200 {
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                return server;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("valkey-server did not start on port {port}");
    }

    /// `redis://[:password@]127.0.0.1:<port>`.
    pub fn url(&self) -> String {
        match &self.password {
            Some(p) => format!("redis://:{p}@127.0.0.1:{}", self.port),
            None => format!("redis://127.0.0.1:{}", self.port),
        }
    }

    /// The port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Stops the server (to test an outage); it does not come back.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ValkeyServer {
    fn drop(&mut self) {
        self.kill();
    }
}
