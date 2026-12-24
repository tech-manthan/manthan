use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use async_trait::async_trait;

/// One outgoing mail to a single recipient. `Debug` leaves out the bodies, which hold links.
#[derive(Clone, PartialEq, Eq)]
pub struct EmailMessage {
    /// Recipient address.
    pub to: String,
    /// Subject line.
    pub subject: String,
    /// Plain text, always present.
    pub text_body: String,
    /// HTML alternative.
    pub html_body: Option<String>,
    /// For logs and metrics, which never show the body or its link.
    pub kind: EmailKind,
}

impl std::fmt::Debug for EmailMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmailMessage")
            .field("to", &self.to)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Why a mail is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EmailKind {
    /// Email verification link.
    VerifyEmail,
    /// Password reset link.
    PasswordReset,
    /// Invite link.
    Invite,
    /// Waitlist approval, with the invite link.
    WaitlistApproved,
    /// Tells a user that a key was created on their account.
    ApiKeyCreated,
    /// Tells the other admins that someone became admin.
    AdminCreated,
    /// Tells an account owner that someone tried to sign up with their address (request 10).
    SignupExisting,
}

/// Sends mail. A failure never fails the request that triggered it.
#[async_trait]
pub trait Mailer: Send + Sync + 'static {
    /// Sends one message.
    async fn send(&self, message: EmailMessage) -> Result<(), MailError>;
}

/// Why a mail was not sent.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum MailError {
    /// The server could not be reached.
    #[error("transport: {0}")]
    Transport(String),
    /// The server refused the message.
    #[error("rejected: {0}")]
    Rejected(String),
}

/// Development mailer: appends each message, with its link, to a file that only the owner can read
/// (GAP-18). The main log learns only the kind of mail.
#[derive(Debug)]
pub struct LogMailer {
    path: PathBuf,
}

impl LogMailer {
    /// `path` is `{data.dir}/mail.log`.
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

fn append(path: &Path, text: &str) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    let mut file = manthan_os::fs::open_private(options.append(true).create(true), path)?;
    // The file may be older than this rule.
    if !manthan_os::fs::is_private(path)? {
        manthan_os::fs::restrict_file(path)?;
    }
    // One write, so concurrent mails do not mix.
    file.write_all(text.as_bytes())
}

#[async_trait]
impl Mailer for LogMailer {
    async fn send(&self, message: EmailMessage) -> Result<(), MailError> {
        let path = self.path.clone();
        let EmailMessage {
            to,
            subject,
            text_body,
            kind,
            ..
        } = message;
        let text = format!("--- {kind:?}\nTo: {to}\nSubject: {subject}\n\n{text_body}\n\n");
        let written = tokio::task::spawn_blocking(move || append(&path, &text)).await;
        written
            .map_err(io::Error::other)
            .and_then(|r| r)
            .map_err(|e| MailError::Transport(e.to_string()))?;
        tracing::info!(?kind, "mail written to the mail log");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::sync::{Arc, Mutex};

    use tracing::field::{Field, Visit};
    use tracing::{Event, Metadata, Subscriber, span};

    use super::*;
    use crate::bounded::lock;

    /// Keeps the fields of every log event.
    #[derive(Clone, Default)]
    struct Logs(Arc<Mutex<String>>);

    impl Visit for Logs {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            writeln!(lock(&self.0), "{field}={value:?}").unwrap();
        }
    }

    impl Subscriber for Logs {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            event.record(&mut self.clone());
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    /// T-EGR-01
    #[tokio::test]
    async fn log_mailer_writes_owner_only_mail_file() {
        let logs = Logs::default();
        let _guard = tracing::subscriber::set_default(logs.clone());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mail.log");
        fs::write(&path, "older\n").unwrap();
        manthan_os::fs::testing::loosen(&path).unwrap();
        let link = "https://manthan.test/reset-password#token=SENTINEL";
        let mail = EmailMessage {
            to: "a@x.test".to_owned(),
            subject: "Reset your password".to_owned(),
            text_body: link.to_owned(),
            html_body: None,
            kind: EmailKind::PasswordReset,
        };
        assert!(!format!("{mail:?}").contains("SENTINEL"));
        LogMailer::new(path.clone()).send(mail).await.unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("older\n") && text.contains(link));
        assert!(
            manthan_os::fs::is_private(&path).unwrap(),
            "{:?}",
            manthan_os::fs::access(&path)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let logs = lock(&logs.0).clone();
        assert!(logs.contains("PasswordReset"), "{logs}");
        assert!(!logs.contains("SENTINEL"), "{logs}");
    }
}
