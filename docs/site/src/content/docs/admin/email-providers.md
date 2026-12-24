---
title: Email providers
description: SMTP settings for Amazon SES, Resend, Brevo, Postmark, Gmail, Zoho and any other provider, and what to check when a test mail fails.
sidebar:
  order: 9
---

Every provider works the same way for Manthan: a host, a port, a TLS mode, a username and a
password. The password goes in a file or an environment variable, never in the config file (see
[Where the password goes](../email/#where-the-password-goes)). After you change the settings,
restart the server, run `doctor` and send a test message as shown in
[Email](../email/#check-that-it-works).

Starting from nothing (no domain, no provider account)? Follow
[Send email from your own domain](../own-domain-email/) first: it covers buying a domain, the DNS
records and Amazon SES end to end.

| Provider | `smtp.host` | `smtp.port` / `smtp.tls` | `smtp.username` | Password |
|---|---|---|---|---|
| Amazon SES (recommended) | `email-smtp.<region>.amazonaws.com` | `587` / `starttls` (or `465` / `tls`) | SMTP user name from **SMTP settings** | SMTP password (not an AWS access key) |
| Resend | `smtp.resend.com` | `587` / `starttls` (or `465` / `tls`) | `resend` | an API key with sending access |
| Brevo | `smtp-relay.brevo.com` | `587` / `starttls` | the SMTP login shown under **SMTP & API** | an SMTP key (not the API key) |
| Postmark | `smtp.postmarkapp.com` | `587` / `starttls` | the Server API token | the Server API token |
| Gmail (testing only) | `smtp.gmail.com` | `587` / `starttls` | your full Gmail address | a 16-character app password |
| Zoho Mail | `smtp.zoho.com` (`smtp.zoho.eu`, `smtp.zoho.in`, ... by data centre) | `587` / `starttls` (or `465` / `tls`) | the mailbox address | an application-specific password |

## Amazon SES

The full walk-through (region, domain identity with Easy DKIM, custom MAIL FROM, SMTP
credentials, the sandbox, bounces and complaints) is in
[Send email from your own domain](../own-domain-email/#7-amazon-ses-step-by-step).

## Resend

1. In Resend, **Domains** → **Add domain** → `example.com`. Add the records it shows (a DKIM
   `TXT`, and an `MX` plus an SPF `TXT` on its sending subdomain). Wait for **Verified**.
2. **API keys** → create a key with **Sending access** only.
3. Configure:

   ```toml
   [email]
   mailer = "smtp"
   from = "Manthan <no-reply@example.com>"
   smtp.host = "smtp.resend.com"
   smtp.port = 587
   smtp.tls = "starttls"
   smtp.username = "resend"
   ```

   The password is the API key.

## Brevo

1. In Brevo, **Senders, domains and dedicated IPs** → **Domains** → add and authenticate
   `example.com` (DKIM and the Brevo code; add DMARC if it asks).
2. **SMTP & API** → **SMTP** shows the server, your **login**, and lets you **generate an SMTP
   key**. The SMTP key is not the API key.
3. Configure `smtp.host = "smtp-relay.brevo.com"`, `smtp.port = 587`, `smtp.tls = "starttls"` and
   `smtp.username` = the login; the password is the SMTP key.

## Postmark

1. Verify the domain (DKIM and Return-Path `CNAME`), or at least add a **Sender signature**.
2. In your Postmark server, **API Tokens** → copy the **Server API token**.
3. Configure `smtp.host = "smtp.postmarkapp.com"`, `smtp.port = 587`, `smtp.tls = "starttls"`;
   the username and the password are both the Server API token. Mails go to the default
   transactional stream.

## Gmail with an app password

Good for trying things out with a few people you know, not for open sign-up.

1. Turn on **2-Step Verification** for the Google account.
2. Create an **app password** (Google Account → Security → App passwords) and copy the 16
   characters.
3. Configure `smtp.host = "smtp.gmail.com"`, `smtp.port = 587`, `smtp.tls = "starttls"` and
   `smtp.username` = your full Gmail address; the password is the app password.

Caveats: `from` must be the Gmail address or an alias added in Gmail, so recipients see a
personal address, not your domain; a personal account may send to only about 500 recipients a
day (Google Workspace about 2000); Google may revoke the app password when the account password
changes; Workspace administrators can turn app passwords off; and the mails share your personal
account's reputation.

## Zoho Mail

If your domain's mailbox is at Zoho:

1. Make sure the domain is verified in Zoho Mail and its SPF and DKIM records are added (Zoho
   Mail admin console → **Domains** → **Email configuration**).
2. With two-factor sign-in, create an **application-specific password** (Zoho account →
   **Security** → **App passwords**).
3. Configure `smtp.host` for your data centre, `smtp.port = 587` with `smtp.tls = "starttls"`
   (or 465 with `"tls"`), and `smtp.username` = the mailbox address. `from` must be that address
   or one of its aliases. Daily sending limits are those of the mailbox plan.

## Any other SMTP provider

Look for "SMTP settings" or "SMTP relay" in the provider's help. You need:

| Manthan key | The provider's name for it |
|---|---|
| `smtp.host` | SMTP server, SMTP host, relay host |
| `smtp.port` and `smtp.tls` | `587` with `starttls` (most common), or `465` with `tls` (often called "SSL") |
| `smtp.username` | SMTP login or user name; often an email address or a fixed word |
| password (file or env) | SMTP password, SMTP key, or an API key used as the password |

Then verify the domain (DKIM, SPF) as that provider describes, and send a test message.

## When the test fails

| Settings → Email or doctor says | What to check |
|---|---|
| could not be reached (`connect`) | `smtp.host` and `smtp.port`; that this machine may connect out on that port (many networks block 25, some block 587: try 465 with `tls`) |
| did not answer in time (`timeout`) | the same; or raise `email.smtp.timeout` |
| TLS failed (`tls`) | `starttls` with 587, `tls` with 465; the host name must match the server's certificate |
| refused the username or password (`auth`) | the username, the password file (no extra spaces, quotes or line breaks inside), and for SES that these are SMTP credentials of the same region |
| refused the message (`rejected`) | that `from` uses a verified domain or address; in the SES sandbox, that the recipient is verified too |
| refused for now (`temporary`) | the provider's sending limits; the server tries again by itself |
| accepted, but nothing arrives | the spam folder, the provider's sending log, and the DNS checks in [Check the records](../own-domain-email/#check-the-records) |
