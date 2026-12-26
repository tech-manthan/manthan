use manthan_protocol::manthan::admin::{EmailErrorClass, EmailTestRequest};
use pretty_assertions::assert_eq;

use super::*;

fn to(address: Option<&str>) -> EmailTestRequest {
    EmailTestRequest {
        to: address.map(str::to_owned),
    }
}

#[tokio::test]
async fn an_admin_sends_a_test_mail_to_themselves_and_it_is_audited() {
    for w in worlds().await {
        w.user("root@x.test", Role::Admin).await;
        let admin = Caller::User(w.session("root@x.test").await);
        let result = w
            .svc
            .send_test_email(&admin, to(None), meta())
            .await
            .unwrap();
        assert!(result.sent);
        assert_eq!(result.to, "root@x.test");
        assert_eq!(result.error, None);
        let mails = w.mails(EmailKind::Test).await;
        assert_eq!(mails.len(), 1);
        assert!(mails[0].text_body.contains("root@x.test"));
        assert!(mails[0].html_body.is_some(), "email.html is on by default");
        let audited = w.audited("email.test");
        assert_eq!(
            audited,
            [json!({"sent": true, "error": null, "to_self": true})]
        );
        let status = w.svc.email_status(&admin).await.unwrap();
        assert_eq!((status.sent, status.failed), (1, 0));
        assert!(status.last_success_at.is_some());
        assert_eq!(status.mailer, "log");
    }
}

#[tokio::test]
async fn a_failed_test_mail_says_why_without_details() {
    for w in worlds().await {
        w.user("root@x.test", Role::Admin).await;
        let admin = Caller::User(w.session("root@x.test").await);
        let refused = MailError::Rejected("status 554".to_owned());
        w.mailer.recorded.fail_with(Some(refused));
        let result = w
            .svc
            .send_test_email(&admin, to(Some("ops@x.test")), meta())
            .await
            .unwrap();
        assert!(!result.sent);
        assert_eq!(result.error, Some(EmailErrorClass::Rejected));
        assert!(result.hint.unwrap().contains("verified"));
        let audited = w.audited("email.test");
        assert_eq!(
            audited,
            [json!({"sent": false, "error": "rejected", "to_self": false})]
        );
        let status = w.svc.email_status(&admin).await.unwrap();
        assert_eq!(status.failed, 1);
        assert_eq!(status.last_error, Some(EmailErrorClass::Rejected));
    }
}

#[tokio::test]
async fn test_mails_are_admin_only_rate_limited_and_checked() {
    for w in worlds().await {
        w.user("root@x.test", Role::Admin).await;
        w.user("m@x.test", Role::Member).await;
        let member = Caller::User(w.session("m@x.test").await);
        let refused = w.svc.send_test_email(&member, to(None), meta()).await;
        assert_eq!(code(refused), ErrorCode::AdminRequired);
        assert_eq!(
            code(w.svc.email_status(&member).await),
            ErrorCode::AdminRequired
        );
        let admin = Caller::User(w.session("root@x.test").await);
        let bad = w
            .svc
            .send_test_email(&admin, to(Some("nope")), meta())
            .await;
        assert_eq!(code(bad), ErrorCode::InvalidEmail);
        w.flags.set("email.test.per_hour", json!(2));
        for _ in 0..2 {
            w.svc
                .send_test_email(&admin, to(None), meta())
                .await
                .unwrap();
        }
        let limited = w.svc.send_test_email(&admin, to(None), meta()).await;
        assert_eq!(code(limited), ErrorCode::TooManyAttempts);
        w.flags.set("email.html", json!(false));
        w.after(Duration::from_hours(2));
        w.svc
            .send_test_email(&admin, to(None), meta())
            .await
            .unwrap();
        let mails = w.mails(EmailKind::Test).await;
        assert_eq!(mails.last().unwrap().html_body, None);
    }
}

#[tokio::test]
async fn a_budget_alert_mails_each_address_once() {
    for w in worlds().await {
        let alert = crate::BudgetAlertMail {
            org_name: "Acme".into(),
            used: 41,
            budget: 50,
            percent: 80,
            to: vec!["owner@x.test".into(), "admin@x.test".into()],
        };
        w.svc.mail_budget_alert(alert);
        let mails = w.mails(EmailKind::BudgetAlert).await;
        let to: Vec<&str> = mails.iter().map(|m| m.to.as_str()).collect();
        assert_eq!(to, ["owner@x.test", "admin@x.test"]);
        let mail = &mails[0];
        assert_eq!(mail.subject, "Acme has used 80% of its token budget");
        assert!(mail.text_body.contains("41 tokens"), "{}", mail.text_body);
        assert!(mail.text_body.contains("50 tokens a month"));
    }
}
