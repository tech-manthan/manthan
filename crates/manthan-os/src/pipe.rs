//! Windows named pipes that only the current user can open: the pipe's DACL grants access to the
//! user's SID and nobody else, remote clients are rejected, and the first instance is created
//! with `FILE_FLAG_FIRST_PIPE_INSTANCE`, so a pipe another process already made under the same
//! name is an error rather than a shared name.
//!
//! The name and path helpers run everywhere; creating and inspecting pipes is Windows only.

/// The full path of the pipe called `name`: `\\.\pipe\<name>`.
#[must_use]
pub fn pipe_path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

/// Whether `name` is a pipe name Manthan accepts: not empty, at most 200 characters, and only
/// ASCII letters, digits, `-`, `_` and `.` (no backslashes, so it cannot reach another path).
#[must_use]
pub fn valid_pipe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(windows)]
pub use crate::windows::pipe::{create_private_pipe, granted_sids};

/// The SID of the user this process runs as (`S-1-5-21-...`), which a private pipe grants.
#[cfg(windows)]
pub fn current_user_sid() -> std::io::Result<String> {
    crate::windows::current_user_sid()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_names_and_paths() {
        assert_eq!(pipe_path("manthan-1"), r"\\.\pipe\manthan-1");
        assert!(valid_pipe_name("manthan_app.server-2"));
        for bad in ["", "a/b", r"a\b", "a b", "ä", &"x".repeat(201)] {
            assert!(!valid_pipe_name(bad), "{bad}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_private_pipe_grants_only_the_user_and_cannot_be_squatted() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::windows::named_pipe::ClientOptions;

        let path = pipe_path(&format!("manthan-os-test-{}", std::process::id()));
        let server = create_private_pipe(&path, true).unwrap();
        assert_eq!(
            granted_sids(&server).unwrap(),
            [current_user_sid().unwrap()]
        );

        // The name is taken: another first instance is refused, a further instance is not.
        let squat = create_private_pipe(&path, true).unwrap_err();
        assert_eq!(
            squat.kind(),
            std::io::ErrorKind::PermissionDenied,
            "{squat}"
        );
        let second = create_private_pipe(&path, false).unwrap();
        assert_eq!(
            granted_sids(&second).unwrap(),
            [current_user_sid().unwrap()]
        );

        // The user can connect and talk.
        let mut client = ClientOptions::new().open(&path).unwrap();
        let mut server = server;
        server.connect().await.unwrap();
        client.write_all(b"ping").await.unwrap();
        let mut got = [0_u8; 4];
        server.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"ping");
    }
}
