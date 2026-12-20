//! The text of every mail. Links carry their secret in the URL fragment (GAP-08).

use manthan_db::{ApiKeyRow, UserRow};

use crate::secrets::API_KEY_PREFIX;
use crate::{EmailKind, EmailMessage};

fn message(to: &str, kind: EmailKind, subject: &str, text_body: String) -> EmailMessage {
    EmailMessage {
        to: to.to_owned(),
        subject: subject.to_owned(),
        text_body,
        html_body: None,
        kind,
    }
}

pub fn verify(to: &str, link: &str) -> EmailMessage {
    let text = format!(
        "Confirm this email address to finish setting up your Manthan account:\n\n{link}\n\n\
         If you did not sign up, ignore this message."
    );
    message(
        to,
        EmailKind::VerifyEmail,
        "Confirm your email address",
        text,
    )
}

pub fn reset(to: &str, link: &str) -> EmailMessage {
    let text = format!(
        "Choose a new password for your Manthan account:\n\n{link}\n\nThis logs out every \
         device and revokes every API key.\nIf you did not ask for this, ignore this message."
    );
    message(to, EmailKind::PasswordReset, "Reset your password", text)
}

pub fn invite(to: &str, link: &str) -> EmailMessage {
    let text = format!("You are invited to Manthan. Create your account here:\n\n{link}");
    message(to, EmailKind::Invite, "Your invitation to Manthan", text)
}

pub fn waitlist_approved(to: &str, link: &str) -> EmailMessage {
    let text = format!("Your request was approved. Create your Manthan account here:\n\n{link}");
    let subject = "Your Manthan account is ready to create";
    message(to, EmailKind::WaitlistApproved, subject, text)
}

pub fn api_key_created(to: &str, key: &ApiKeyRow, when: &str, ip: &str) -> EmailMessage {
    let ip = if ip.is_empty() { "the server" } else { ip };
    let text = format!(
        "A new API key was created for your Manthan account.\n\nName: {}\n\
         Key: {API_KEY_PREFIX}{}...\nTime: {when}\nFrom: {ip}\n\n\
         If this was not you, reset your password now: that revokes every key.",
        key.name, key.prefix
    );
    message(
        to,
        EmailKind::ApiKeyCreated,
        "A new API key was created",
        text,
    )
}

pub fn admin_created(to: &str, admin: &UserRow, when: &str) -> EmailMessage {
    let text = format!(
        "{} became an administrator of Manthan at {when}.\n\n\
         If you did not expect this, check the audit log.",
        admin.email
    );
    message(
        to,
        EmailKind::AdminCreated,
        "A new Manthan administrator",
        text,
    )
}
