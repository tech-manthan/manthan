use async_trait::async_trait;

/// One outgoing mail to a single recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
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
