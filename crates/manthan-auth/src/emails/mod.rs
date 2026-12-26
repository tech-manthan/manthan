//! The content of every mail. Links carry their secret in the URL fragment.
//!
//! Each template is a [`Letter`]: a subject, a heading and blocks of text, links and facts. The
//! plain-text part is the source of truth; the HTML part (flag `email.html`) renders the same
//! blocks in the Instrument style ([`html`]), with every value escaped.

mod html;

use crate::{EmailKind, EmailMessage};

/// Branding of the mails, from `[email]` (config).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brand {
    /// `email.product_name`: subjects, texts and the wordmark.
    pub product_name: String,
    /// `email.accent`: `#rrggbb`, the thin rule at the top of the HTML part.
    pub accent: String,
}

impl Default for Brand {
    fn default() -> Self {
        let email = manthan_config::EmailConfig::default();
        Self {
            product_name: email.product_name,
            accent: email.accent,
        }
    }
}

/// One block of a letter.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Block {
    /// A paragraph; `\n` breaks a line.
    Text(String),
    /// A link the reader should open: a button in HTML, the bare URL in text.
    Link { label: &'static str, url: String },
    /// Labelled values, one a line.
    Facts(Vec<(&'static str, String)>),
}

/// The content of one mail.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Letter {
    subject: String,
    heading: String,
    blocks: Vec<Block>,
}

impl Letter {
    fn new(subject: impl Into<String>) -> Self {
        let subject = subject.into();
        Self {
            heading: subject.clone(),
            subject,
            blocks: Vec::new(),
        }
    }

    fn text(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Text(text.into()));
        self
    }

    fn link(mut self, label: &'static str, url: &str) -> Self {
        self.blocks.push(Block::Link {
            label,
            url: url.to_owned(),
        });
        self
    }

    fn facts(mut self, facts: Vec<(&'static str, String)>) -> Self {
        self.blocks.push(Block::Facts(facts));
        self
    }

    /// The plain-text part: blocks separated by a blank line.
    fn plain(&self) -> String {
        let blocks: Vec<String> = self
            .blocks
            .iter()
            .map(|block| match block {
                Block::Text(text) => text.clone(),
                Block::Link { url, .. } => url.clone(),
                Block::Facts(facts) => facts
                    .iter()
                    .map(|(label, value)| format!("{label}: {value}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            })
            .collect();
        blocks.join("\n\n")
    }
}

/// Builds the mails, with the brand and whether an HTML part is wanted.
#[derive(Clone, Debug)]
pub struct Composer<'a> {
    brand: &'a Brand,
    html: bool,
}

impl<'a> Composer<'a> {
    /// `html` is the value of flag `email.html`.
    pub fn new(brand: &'a Brand, html: bool) -> Self {
        Self { brand, html }
    }

    fn name(&self) -> &str {
        &self.brand.product_name
    }

    fn finish(&self, to: &str, kind: EmailKind, letter: &Letter) -> EmailMessage {
        EmailMessage {
            to: to.to_owned(),
            subject: letter.subject.clone(),
            text_body: letter.plain(),
            html_body: self.html.then(|| html::render(self.brand, letter)),
            kind,
        }
    }

    pub fn verify(&self, to: &str, link: &str) -> EmailMessage {
        let letter = Letter::new("Confirm your email address")
            .text(format!(
                "Confirm this email address to finish setting up your {} account:",
                self.name()
            ))
            .link("Confirm email address", link)
            .text("If you did not sign up, ignore this message.");
        self.finish(to, EmailKind::VerifyEmail, &letter)
    }

    /// No secret in it: anybody can make the server send this mail, so it only points at the
    /// pages.
    pub fn signup_existing(&self, to: &str, sign_in: &str, forgot: &str) -> EmailMessage {
        let letter = Letter::new("Someone tried to sign up with this address")
            .text(format!(
                "Someone tried to sign up for {} with this email address, which already has an \
                 account. Nothing about your account was changed.",
                self.name()
            ))
            .text("If it was you, sign in here:")
            .link("Sign in", sign_in)
            .text("Forgot your password? Choose a new one here:")
            .link("Choose a new password", forgot)
            .text("If it was not you, you can ignore this message.");
        self.finish(to, EmailKind::SignupExisting, &letter)
    }

    pub fn reset(&self, to: &str, link: &str) -> EmailMessage {
        let letter = Letter::new("Reset your password")
            .text(format!(
                "Choose a new password for your {} account:",
                self.name()
            ))
            .link("Choose a new password", link)
            .text(
                "This logs out every device and revokes every API key.\nIf you did not ask for \
                 this, ignore this message.",
            );
        self.finish(to, EmailKind::PasswordReset, &letter)
    }

    pub fn invite(&self, to: &str, link: &str) -> EmailMessage {
        let name = self.name();
        let letter = Letter::new(format!("Your invitation to {name}"))
            .text(format!(
                "You are invited to {name}. Create your account here:"
            ))
            .link("Create your account", link);
        self.finish(to, EmailKind::Invite, &letter)
    }

    pub fn waitlist_approved(&self, to: &str, link: &str) -> EmailMessage {
        let name = self.name();
        let letter = Letter::new(format!("Your {name} account is ready to create"))
            .text(format!(
                "Your request was approved. Create your {name} account here:"
            ))
            .link("Create your account", link);
        self.finish(to, EmailKind::WaitlistApproved, &letter)
    }

    /// `key_hint` is the shown prefix of the key, e.g. `mk_AbCd...`.
    pub fn api_key_created(
        &self,
        to: &str,
        key_name: &str,
        key_hint: &str,
        when: &str,
        ip: &str,
    ) -> EmailMessage {
        let ip = if ip.is_empty() { "the server" } else { ip };
        let letter = Letter::new("A new API key was created")
            .text(format!(
                "A new API key was created for your {} account.",
                self.name()
            ))
            .facts(vec![
                ("Name", key_name.to_owned()),
                ("Key", key_hint.to_owned()),
                ("Time", when.to_owned()),
                ("From", ip.to_owned()),
            ])
            .text("If this was not you, reset your password now: that revokes every key.");
        self.finish(to, EmailKind::ApiKeyCreated, &letter)
    }

    pub fn admin_created(&self, to: &str, admin_email: &str, when: &str) -> EmailMessage {
        let name = self.name();
        let letter = Letter::new(format!("A new {name} administrator"))
            .text(format!(
                "{admin_email} became an administrator of {name} at {when}."
            ))
            .text("If you did not expect this, check the audit log.");
        self.finish(to, EmailKind::AdminCreated, &letter)
    }

    /// A sign-in link. `minutes` is how long it works.
    pub fn sign_in_link(&self, to: &str, link: &str, minutes: u64) -> EmailMessage {
        let letter = Letter::new(format!("Sign in to {}", self.name()))
            .text(format!(
                "Open this link to sign in to {}. It works once, for {minutes} minutes:",
                self.name()
            ))
            .link("Sign in", link)
            .text("If you did not ask to sign in, ignore this message.");
        self.finish(to, EmailKind::SignInLink, &letter)
    }

    /// A sign-in code, typed on the sign-in page.
    pub fn sign_in_code(&self, to: &str, code: &str, minutes: u64) -> EmailMessage {
        let letter = Letter::new(format!("Your {} sign-in code", self.name()))
            .text(format!(
                "Enter this code on the sign-in page. It works once, for {minutes} minutes:"
            ))
            .facts(vec![("Code", code.to_owned())])
            .text(
                "If you did not ask to sign in, ignore this message. Never tell anyone this code.",
            );
        self.finish(to, EmailKind::SignInCode, &letter)
    }

    /// An organisation passed `percent` % of its monthly token budget.
    pub fn budget_alert(
        &self,
        to: &str,
        org_name: &str,
        used: u64,
        budget: u64,
        percent: u8,
        when: &str,
    ) -> EmailMessage {
        let letter = Letter::new(format!(
            "{org_name} has used {percent}% of its token budget"
        ))
        .text(format!(
            "The organisation {org_name} on {} has passed {percent}% of its monthly token \
                 budget. Requests in the organisation stop when the budget is used up, until the \
                 next month (UTC) or until an owner or admin raises the budget.",
            self.name()
        ))
        .facts(vec![
            ("Used", format!("{} tokens", grouped(used))),
            ("Budget", format!("{} tokens a month", grouped(budget))),
            ("Time", when.to_owned()),
        ])
        .text("You get this message once a month, as an owner or admin of the organisation.");
        self.finish(to, EmailKind::BudgetAlert, &letter)
    }

    /// `POST /admin/email/test`.
    pub fn test(&self, to: &str, by: &str, when: &str) -> EmailMessage {
        let name = self.name();
        let letter = Letter::new(format!("Test email from {name}"))
            .text(format!(
                "This is a test message from {name}. If you can read it, email delivery works."
            ))
            .facts(vec![("Sent by", by.to_owned()), ("Time", when.to_owned())])
            .text("Nothing else needs to be done. You can delete this message.");
        self.finish(to, EmailKind::Test, &letter)
    }
}

/// `4100000` as `4,100,000`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests;
