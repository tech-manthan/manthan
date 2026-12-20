use async_trait::async_trait;
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport as _, Message, Tokio1Executor};
use manthan_config::{EmailConfig, SmtpConfig, SmtpTls};

use crate::{EmailMessage, MailError, Mailer, SetupError};

type Transport = AsyncSmtpTransport<Tokio1Executor>;

/// Sends through the SMTP server of `[email.smtp]`.
pub struct SmtpMailer {
    from: Mailbox,
    transport: Transport,
}

impl std::fmt::Debug for SmtpMailer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpMailer").finish_non_exhaustive()
    }
}

fn bad(reason: &str) -> SetupError {
    SetupError::BadEmailConfig(reason.to_owned())
}

fn is_loopback(host: &str) -> bool {
    let ip = host.trim_start_matches('[').trim_end_matches(']');
    host == "localhost"
        || ip
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn transport(cfg: &SmtpConfig) -> Result<Transport, SetupError> {
    if cfg.host.is_empty() {
        return Err(bad("smtp.host is empty"));
    }
    let builder = match cfg.tls {
        // "Required": a server without STARTTLS gets no mail, rather than mail in clear text.
        SmtpTls::Starttls => Transport::starttls_relay(&cfg.host),
        SmtpTls::Tls => Transport::relay(&cfg.host),
        SmtpTls::None if is_loopback(&cfg.host) => Ok(Transport::builder_dangerous(&cfg.host)),
        SmtpTls::None => return Err(bad("smtp.tls = \"none\" needs a loopback smtp.host")),
    };
    let mut builder = builder
        .map_err(|_| bad("smtp.host is not a valid name"))?
        .port(cfg.port)
        .timeout(Some(cfg.timeout));
    if !cfg.username.is_empty() {
        let password = cfg.password.as_ref().map(|p| p.expose().clone());
        let password = password.ok_or_else(|| bad("smtp.username is set without a password"))?;
        builder = builder.credentials(Credentials::new(cfg.username.clone(), password));
    }
    Ok(builder.build())
}

impl SmtpMailer {
    /// Checks the configuration; connects when the first mail is sent.
    pub fn new(cfg: &EmailConfig) -> Result<Self, SetupError> {
        let from = cfg.from.parse();
        Ok(Self {
            from: from.map_err(|_| bad("from is not `Name <address>`"))?,
            transport: transport(&cfg.smtp)?,
        })
    }

    /// `lettre` encodes every header, so no text can add one (T-EGR-01).
    fn encode(&self, message: EmailMessage) -> Result<Message, MailError> {
        let rejected = |what: &str| MailError::Rejected(what.to_owned());
        let to = message.to.parse();
        let mail = Message::builder()
            .from(self.from.clone())
            .to(to.map_err(|_| rejected("invalid recipient"))?)
            .subject(message.subject);
        let mail = match message.html_body {
            Some(html) => {
                mail.multipart(MultiPart::alternative_plain_html(message.text_body, html))
            }
            None => mail
                .header(lettre::message::header::ContentType::TEXT_PLAIN)
                .body(message.text_body),
        };
        mail.map_err(|_| rejected("could not encode the message"))
    }
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, message: EmailMessage) -> Result<(), MailError> {
        let mail = self.encode(message)?;
        // The server's own words may quote the recipient, so only its status code is kept.
        let sent = self.transport.send(mail).await;
        sent.map(drop).map_err(|error| match error.status() {
            Some(code) => MailError::Rejected(format!("status {code}")),
            None if error.is_timeout() => MailError::Transport("timeout".to_owned()),
            None if error.is_tls() => MailError::Transport("TLS failed".to_owned()),
            None => MailError::Transport("the connection failed".to_owned()),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use manthan_config::Secret;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    use super::*;
    use crate::EmailKind;

    /// A one-connection SMTP server on loopback that returns everything the client said. `refuse`
    /// = answer `RCPT` with 550 and a text that quotes the address.
    async fn server(refuse: bool) -> (u16, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (read, mut write) = socket.into_split();
            let mut lines = BufReader::new(read).lines();
            let mut said = String::new();
            let mut in_data = false;
            write.write_all(b"220 test\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                said.push_str(&line);
                said.push('\n');
                let verb = line.split([' ', ':']).next().unwrap_or("");
                let answer = match verb {
                    _ if in_data && line != "." => continue,
                    "." => "250 queued",
                    "EHLO" => "250-test\r\n250 AUTH PLAIN",
                    "AUTH" => "235 ok",
                    "RCPT" if refuse => "550 no such user asha@example.test",
                    "DATA" => "354 go",
                    "QUIT" => "221 bye",
                    _ => "250 ok",
                };
                in_data = verb == "DATA";
                let answer = format!("{answer}\r\n");
                if write.write_all(answer.as_bytes()).await.is_err() || verb == "QUIT" {
                    break;
                }
            }
            said
        });
        (port, task)
    }

    fn config(port: u16, tls: SmtpTls) -> EmailConfig {
        EmailConfig {
            from: "Manthan <no-reply@manthan.test>".to_owned(),
            smtp: SmtpConfig {
                host: "127.0.0.1".to_owned(),
                port,
                tls,
                username: "relay".to_owned(),
                password: Some(Secret::new("SENTINEL".to_owned())),
                timeout: Duration::from_secs(5),
                ..SmtpConfig::default()
            },
            ..EmailConfig::default()
        }
    }

    fn mail() -> EmailMessage {
        EmailMessage {
            to: "asha@example.test".to_owned(),
            subject: "Hello\r\nBcc: evil@example.test".to_owned(),
            text_body: "the link".to_owned(),
            html_body: None,
            kind: EmailKind::Invite,
        }
    }

    #[tokio::test]
    async fn smtp_delivers_one_message_and_no_injected_header() {
        let (port, server) = server(false).await;
        let mailer = SmtpMailer::new(&config(port, SmtpTls::None)).unwrap();
        mailer.send(mail()).await.unwrap();
        drop(mailer);
        let said = server.await.unwrap();
        assert!(said.contains("MAIL FROM:<no-reply@manthan.test>"), "{said}");
        assert_eq!(said.matches("RCPT TO:").count(), 1, "{said}");
        assert!(said.contains("RCPT TO:<asha@example.test>"), "{said}");
        assert!(said.contains("the link"), "{said}");
        assert!(!said.lines().any(|l| l.starts_with("Bcc:")), "{said}");
    }

    #[tokio::test]
    async fn smtp_refusal_does_not_repeat_the_address() {
        let (port, _server) = server(true).await;
        let mailer = SmtpMailer::new(&config(port, SmtpTls::None)).unwrap();
        let error = mailer.send(mail()).await.unwrap_err();
        assert_eq!(error, MailError::Rejected("status 550".to_owned()));
    }

    #[tokio::test]
    async fn smtp_never_falls_back_to_clear_text() {
        let (port, server) = server(false).await;
        let mailer = SmtpMailer::new(&config(port, SmtpTls::Starttls)).unwrap();
        let error = mailer.send(mail()).await.unwrap_err();
        assert!(matches!(error, MailError::Transport(_)), "{error:?}");
        drop(mailer);
        let said = server.await.unwrap();
        assert!(!said.contains("AUTH") && !said.contains("MAIL"), "{said}");
    }

    #[tokio::test]
    async fn bad_smtp_settings_are_refused_without_quoting_the_password() {
        let mut remote = config(25, SmtpTls::None);
        remote.smtp.host = "mail.example.test".to_owned();
        let mut no_password = config(25, SmtpTls::None);
        no_password.smtp.password = None;
        let mut no_host = config(25, SmtpTls::Tls);
        no_host.smtp.host = String::new();
        let mut no_from = config(25, SmtpTls::None);
        no_from.from = String::new();
        for cfg in [remote, no_password, no_host, no_from] {
            let error = SmtpMailer::new(&cfg).unwrap_err();
            assert!(matches!(error, SetupError::BadEmailConfig(_)));
            assert!(!format!("{error} {error:?}").contains("SENTINEL"));
        }
        let mailer = SmtpMailer::new(&config(25, SmtpTls::None)).unwrap();
        assert!(!format!("{mailer:?}").contains("SENTINEL"));
    }
}
