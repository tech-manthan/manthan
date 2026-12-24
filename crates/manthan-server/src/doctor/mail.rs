//! The `smtp` check: connects to `[email.smtp]`, negotiates TLS and authenticates, then quits.
//! No mail is sent. Skipped for the log mailer and under `--offline`.

use manthan_auth::{SmtpMailer, class_hint};
use manthan_config::{Loaded, MailerKind, SmtpTls};
use manthan_protocol::manthan::admin::EmailErrorClass;

use super::remote::network_skip;
use super::{DoctorOptions, Report};

const CHECK: &str = "smtp";

/// Runs the check.
pub async fn smtp(report: &mut Report, loaded: &Loaded, options: &DoctorOptions) {
    let email = &loaded.config.email;
    if email.mailer == MailerKind::Log {
        report.skip(CHECK, "email.mailer = log: nothing is sent");
        return;
    }
    if network_skip(report, CHECK, options) {
        return;
    }
    let smtp = &email.smtp;
    let target = format!("{}:{}", smtp.host, smtp.port);
    let mailer = match SmtpMailer::new(email) {
        Ok(mailer) => mailer,
        Err(error) => {
            report.fail(CHECK, error.to_string(), "fix [email] in the config file");
            return;
        }
    };
    let verified = tokio::time::timeout(options.timeout, mailer.verify()).await;
    let verified = verified.unwrap_or(Err(manthan_auth::MailError::Timeout));
    let tls = match smtp.tls {
        SmtpTls::Starttls => "STARTTLS",
        SmtpTls::Tls => "TLS",
        SmtpTls::None => "no TLS (loopback)",
    };
    match verified {
        Ok(()) if smtp.username.is_empty() => report.warn(
            CHECK,
            format!("{target} answered over {tls}, without authentication"),
            "most providers need email.smtp.username and a password",
        ),
        Ok(()) => report.ok(
            CHECK,
            format!("{target}: {tls} and authentication succeeded (no mail sent)"),
        ),
        Err(error) => {
            let class = error.class();
            let detail = format!("{target}: {error}");
            let hint = class_hint(class);
            if class == EmailErrorClass::Temporary {
                report.warn(CHECK, detail, hint);
            } else {
                report.fail(CHECK, detail, hint);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use manthan_config::{CliOverrides, LoadOptions};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::TcpListener;

    use super::*;
    use crate::doctor::Status;

    /// One connection on loopback; `auth` is the answer to `AUTH`.
    async fn server(auth: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (read, mut write) = socket.into_split();
            let mut lines = BufReader::new(read).lines();
            write.write_all(b"220 test\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                let verb = line.split(' ').next().unwrap_or("");
                assert!(verb != "MAIL" && verb != "DATA", "doctor sent mail");
                let answer = match verb {
                    "EHLO" => "250-test\r\n250 AUTH PLAIN",
                    "AUTH" => auth,
                    "QUIT" => "221 bye",
                    _ => "250 ok",
                };
                let quit = verb == "QUIT";
                if write
                    .write_all(format!("{answer}\r\n").as_bytes())
                    .await
                    .is_err()
                    || quit
                {
                    break;
                }
            }
        });
        port
    }

    fn loaded(port: u16, mailer: MailerKind) -> Loaded {
        let mailer = if mailer == MailerKind::Log {
            "log"
        } else {
            "smtp"
        };
        let env = [
            ("MANTHAN_EMAIL__MAILER", mailer.to_owned()),
            (
                "MANTHAN_EMAIL__FROM",
                "Manthan <no-reply@example.test>".to_owned(),
            ),
            ("MANTHAN_EMAIL__SMTP__HOST", "127.0.0.1".to_owned()),
            ("MANTHAN_EMAIL__SMTP__PORT", port.to_string()),
            ("MANTHAN_EMAIL__SMTP__TLS", "none".to_owned()),
            ("MANTHAN_EMAIL__SMTP__USERNAME", "relay".to_owned()),
            ("MANTHAN_EMAIL__SMTP__PASSWORD", "SENTINEL".to_owned()),
        ];
        let dir = tempfile::tempdir().unwrap();
        let options = LoadOptions {
            path: Some(dir.path().join("none.toml")),
            env: env.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            cli: CliOverrides::default(),
        };
        manthan_config::load(&options).unwrap()
    }

    fn options() -> DoctorOptions {
        DoctorOptions {
            timeout: Duration::from_secs(5),
            ..DoctorOptions::default()
        }
    }

    async fn run(loaded: &Loaded, options: &DoctorOptions) -> (Status, String) {
        let mut report = Report::default();
        smtp(&mut report, loaded, options).await;
        let f = report.findings.pop().unwrap();
        (
            f.status,
            format!("{} {}", f.detail, f.hint.unwrap_or_default()),
        )
    }

    #[tokio::test]
    async fn smtp_check_authenticates_without_sending() {
        let port = server("235 ok").await;
        let (status, text) = run(&loaded(port, MailerKind::Smtp), &options()).await;
        assert_eq!(status, Status::Ok, "{text}");
        assert!(!text.contains("SENTINEL"));
    }

    #[tokio::test]
    async fn smtp_check_fails_with_a_hint_on_bad_credentials() {
        let port = server("535 bad").await;
        let (status, text) = run(&loaded(port, MailerKind::Smtp), &options()).await;
        assert_eq!(status, Status::Fail);
        assert!(text.contains("username or password"), "{text}");
        assert!(!text.contains("SENTINEL"));
    }

    #[tokio::test]
    async fn smtp_check_reports_an_unreachable_server() {
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let (status, text) = run(&loaded(port, MailerKind::Smtp), &options()).await;
        assert_eq!(status, Status::Fail);
        assert!(text.contains("could not be reached"), "{text}");
    }

    #[tokio::test]
    async fn smtp_check_skips_the_log_mailer_and_offline() {
        let (status, _) = run(&loaded(1, MailerKind::Log), &options()).await;
        assert_eq!(status, Status::Skip);
        let offline = DoctorOptions {
            offline: true,
            ..options()
        };
        let (status, text) = run(&loaded(1, MailerKind::Smtp), &offline).await;
        assert_eq!((status, text.trim()), (Status::Skip, "--offline"));
    }
}
