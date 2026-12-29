//! Windows AppContainer runs for the agent's sandbox: a command started in an AppContainer
//! (a low-box token with no capabilities unless asked), from a restricted token without
//! privileges, inside a Job Object that kills it with its parent.
//!
//! The container can read and write only what is granted to its SID by ACL (plus the system
//! files every app may read); [`AppContainerRun::grants`] lists the directories. The command
//! line is built with the quoting rules of the C runtime ([`command_line`]), tested on every OS.

use std::path::PathBuf;

/// One run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppContainerRun {
    /// Container profile name (per project; letters, digits, `.` and `-`).
    pub name: String,
    /// Paths granted to the container, each with whether writes are allowed too.
    pub grants: Vec<(PathBuf, bool)>,
    /// Give the container the `internetClient` and `privateNetworkClientServer` capabilities.
    pub network: bool,
    /// Program.
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
}

/// Quotes one argument for `CreateProcess` as the C runtime parses it back.
#[must_use]
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(other);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// The whole command line: program then arguments, each quoted.
#[must_use]
pub fn command_line(program: &str, args: &[String]) -> String {
    let mut parts = vec![quote_arg(program)];
    parts.extend(args.iter().map(|a| quote_arg(a)));
    parts.join(" ")
}

/// A container name for a project path: `manthan.` plus a stable hash, within the 64
/// characters Windows allows.
#[must_use]
pub fn container_name(project: &std::path::Path) -> String {
    // FNV-1a: stable across runs and versions (unlike `DefaultHasher`).
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in project.to_string_lossy().to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("manthan.sandbox.{h:016x}")
}

/// Runs `run` and waits for it; returns its exit code.
///
/// # Errors
/// The container, the token, an ACL grant or the process could not be created.
#[cfg(windows)]
pub fn run(run: &AppContainerRun) -> std::io::Result<i32> {
    crate::windows::app_container::run(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_follows_the_c_runtime() {
        assert_eq!(quote_arg("plain"), "plain");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg("say \"hi\""), r#""say \"hi\"""#);
        assert_eq!(quote_arg(r"C:\dir\"), r"C:\dir\");
        assert_eq!(quote_arg(r"C:\my dir\"), r#""C:\my dir\\""#);
        assert_eq!(quote_arg(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(
            command_line("bash.exe", &["-c".into(), "echo a b".into()]),
            r#"bash.exe -c "echo a b""#
        );
    }

    #[test]
    fn container_names_are_stable_and_short() {
        let a = container_name(std::path::Path::new(r"C:\work\app"));
        assert_eq!(a, container_name(std::path::Path::new(r"c:\WORK\app")));
        assert_ne!(a, container_name(std::path::Path::new(r"C:\work\other")));
        assert!(a.len() <= 64);
        assert!(a.starts_with("manthan.sandbox."));
    }
}
