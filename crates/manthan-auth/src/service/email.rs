//! `GET /admin/email/status` and `POST /admin/email/test` (request 128).

use std::sync::Arc;
use std::time::Duration;

use manthan_db::Outcome;
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::admin::{EmailStatus, EmailTestRequest, EmailTestResult};
use manthan_protocol::time::UnixMillis;
use serde_json::json;

use super::Inner;
use crate::text::{Email, utc};
use crate::{AuthError, Caller, RequestMeta, class_hint};

const HOUR: Duration = Duration::from_hours(1);

impl Inner {
    pub(super) fn email_status(&self, caller: &Caller) -> Result<EmailStatus, AuthError> {
        self.require_operator(caller)?;
        let mail = &self.settings.mail;
        let health = self.outbox.health();
        let (host, port, tls) = match &mail.smtp {
            Some((host, port, tls)) => (Some(host.clone()), Some(*port), Some(tls.clone())),
            None => (None, None, None),
        };
        Ok(EmailStatus {
            mailer: mail.mailer.clone(),
            from: mail.from.clone(),
            reply_to: mail.reply_to.clone(),
            host,
            port,
            tls,
            authenticated: mail.authenticated,
            html: self.flags.email_html(&EvalContext::default()),
            sent: health.sent,
            failed: health.failed,
            last_success_at: health.last_success.map(UnixMillis::as_secs),
            last_failure_at: health.last_failure.map(UnixMillis::as_secs),
            last_error: health.last_error,
        })
    }

    /// Sends one test mail now (no retries) and says whether the mail server took it. The
    /// recipient defaults to the admin's own address. Rate-limited per admin
    /// (`email.test.per_hour`) and audited as `email.test`.
    pub(super) async fn send_test_email(
        self: &Arc<Self>,
        caller: &Caller,
        req: EmailTestRequest,
        meta: &RequestMeta,
    ) -> Result<EmailTestResult, AuthError> {
        self.require_operator(caller)?;
        let (subject, own) = match caller {
            Caller::User(who) => (who.user.id.to_string(), Some(who.user.email.clone())),
            Caller::Cli => ("cli".to_owned(), None),
            Caller::System => ("system".to_owned(), None),
        };
        let to = req
            .to
            .filter(|t| !t.trim().is_empty())
            .or_else(|| own.clone());
        let to = to.ok_or_else(|| AuthError::new(ErrorCode::InvalidBody).param("to"))?;
        let to = Email::parse(&to).map_err(|e| e.param("to"))?;
        let per_hour = self.flags.email_test_per_hour(&EvalContext::default());
        self.attempt("email_test", subject, per_hour, HOUR)?;

        let by = own.clone().unwrap_or_else(|| "the command line".to_owned());
        let message = self.letters().test(&to.shown, &by, &utc(self.now()));
        let sent = self.outbox.send_now(message).await;
        let error = sent.as_ref().err().map(crate::MailError::class);
        let to_self = own.is_some_and(|own| own.eq_ignore_ascii_case(&to.normalized));
        let outcome = if error.is_none() {
            Outcome::Success
        } else {
            Outcome::Failure
        };
        self.record(
            meta,
            caller.actor(),
            "email.test",
            ("mailer", &self.settings.mail.mailer),
            outcome,
            json!({"sent": error.is_none(), "error": error, "to_self": to_self}),
        )
        .await?;
        Ok(EmailTestResult {
            sent: error.is_none(),
            to: to.shown,
            error,
            hint: error.map(|class| class_hint(class).to_owned()),
        })
    }
}
