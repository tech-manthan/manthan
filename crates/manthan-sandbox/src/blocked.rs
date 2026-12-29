//! Telling the model (and the core) that the sandbox stopped something.
//!
//! When a sandboxed command fails and its output shows a refusal the sandbox causes (or the
//! proxy refused a host while it ran), the tool result ends with a marker line:
//!
//! ```text
//! [blocked by the sandbox: <what>]
//! ```
//!
//! The core finds it with [`find`] and may ask the user "Run outside the sandbox?"
//! (`sandbox.allowUnsandboxedCommands`).

use crate::Mechanism;

/// The start of the marker line.
pub const MARKER: &str = "[blocked by the sandbox";

/// What the sandbox stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    /// Hosts the proxy refused while the command ran.
    pub hosts: Vec<String>,
    /// The first output line that shows a refused file or system operation.
    pub denial: Option<String>,
}

impl Blocked {
    /// The text after `blocked by the sandbox: `.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(line) = &self.denial {
            parts.push(format!(
                "an operation outside what the sandbox allows was refused ({line}); writes are \
                 limited to the project and temp, and secret files cannot be read"
            ));
        }
        if !self.hosts.is_empty() {
            parts.push(format!(
                "the network proxy refused {} (not in sandbox.network.allowedDomains)",
                self.hosts.join(", ")
            ));
        }
        parts.join("; ")
    }

    /// The marker line.
    #[must_use]
    pub fn marker(&self) -> String {
        format!("{MARKER}: {}]", self.summary())
    }
}

/// Output fragments that a sandbox refusal produces, per mechanism.
fn patterns(mechanism: Mechanism) -> &'static [&'static str] {
    match mechanism {
        Mechanism::Seatbelt => &["Operation not permitted", "deny(1)", "sandbox-exec:"],
        Mechanism::Bubblewrap => &["Read-only file system", "Operation not permitted", "bwrap:"],
        Mechanism::Landlock => &[
            "Permission denied",
            "Operation not permitted",
            "manthan sandbox-exec:",
        ],
        Mechanism::AppContainer => &["Access is denied", "Permission denied"],
        _ => &["Operation not permitted"],
    }
}

/// Network failures a client prints when the proxy refused it.
const NETWORK_PATTERNS: &[&str] = &[
    "blocked by the sandbox",
    "CONNECT tunnel failed, response 403",
    "Received HTTP code 403 from proxy",
    "403 Forbidden",
];

/// What blocked a finished command: `refused` are the hosts the proxy refused while it ran.
/// `None` when the command succeeded or nothing in its output points at the sandbox.
#[must_use]
pub fn detect(
    output: &str,
    exit_code: i32,
    mechanism: Mechanism,
    refused: &[String],
) -> Option<Blocked> {
    if exit_code == 0 && refused.is_empty() {
        return None;
    }
    let mut hosts: Vec<String> = Vec::new();
    for h in refused {
        if !hosts.contains(h) {
            hosts.push(h.clone());
        }
    }
    let denial = if exit_code == 0 {
        None
    } else {
        output
            .lines()
            .find(|l| patterns(mechanism).iter().any(|p| l.contains(p)))
            .map(|l| shorten(l.trim(), 200))
    };
    if denial.is_none() && hosts.is_empty() {
        return None;
    }
    // A proxy refusal shows in the output; a denial line that is only the proxy's own
    // message is not a file refusal.
    let denial =
        denial.filter(|l| !NETWORK_PATTERNS.iter().any(|p| l.contains(p)) || hosts.is_empty());
    Some(Blocked { hosts, denial })
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}…")
}

/// The marker's text in a tool result, if there is one.
#[must_use]
pub fn find(text: &str) -> Option<&str> {
    text.lines()
        .rev()
        .find_map(|l| l.strip_prefix(MARKER))
        .map(|rest| rest.trim_start_matches(':').trim().trim_end_matches(']'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_denials_are_found_per_mechanism() {
        let out = "building\n/bin/sh: /etc/x: Operation not permitted\nmore";
        let b = detect(out, 1, Mechanism::Seatbelt, &[]).unwrap();
        assert_eq!(
            b.denial.as_deref(),
            Some("/bin/sh: /etc/x: Operation not permitted")
        );
        assert_eq!(b.hosts, Vec::<String>::new());
        let m = b.marker();
        assert!(m.starts_with("[blocked by the sandbox: an operation outside"));
        assert_eq!(find(&format!("out\n{m}")), Some(b.summary().as_str()));
        assert!(
            detect(
                "touch: x: Read-only file system",
                1,
                Mechanism::Bubblewrap,
                &[]
            )
            .is_some()
        );
        assert!(detect("x: Permission denied", 1, Mechanism::Landlock, &[]).is_some());
        assert!(detect("x: Permission denied", 1, Mechanism::Seatbelt, &[]).is_none());
    }

    #[test]
    fn success_and_ordinary_failures_are_not_blocks() {
        assert!(detect("Operation not permitted", 0, Mechanism::Seatbelt, &[]).is_none());
        assert!(
            detect(
                "error[E0308]: mismatched types",
                101,
                Mechanism::Seatbelt,
                &[]
            )
            .is_none()
        );
        assert_eq!(find("no marker here"), None);
    }

    #[test]
    fn refused_hosts_are_reported_even_when_the_command_succeeds() {
        let hosts = vec![
            "evil.org".to_owned(),
            "evil.org".to_owned(),
            "x.org".to_owned(),
        ];
        let b = detect("ok", 0, Mechanism::Seatbelt, &hosts).unwrap();
        assert_eq!(b.hosts, ["evil.org", "x.org"]);
        assert!(b.summary().contains("refused evil.org, x.org"));
        let b = detect(
            "curl: (56) CONNECT tunnel failed, response 403",
            56,
            Mechanism::Seatbelt,
            &hosts,
        )
        .unwrap();
        assert!(b.denial.is_none());
    }

    #[test]
    fn long_lines_are_shortened() {
        let line = format!("{} Operation not permitted", "x".repeat(500));
        let b = detect(&line, 1, Mechanism::Seatbelt, &[]).unwrap();
        assert!(b.denial.unwrap().chars().count() <= 201);
    }
}
