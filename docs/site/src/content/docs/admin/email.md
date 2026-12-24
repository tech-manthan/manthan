---
title: Email
description: Configure how Manthan Server sends verification, password reset, invite and alert mails, check delivery and send a test message.
sidebar:
  order: 7
---

This page shows how to make the server deliver its mails, and how to check that it does. The
server sends email verification links, password reset links, invites (from admins and waitlist
approvals), a notice for every new API key, an alert to admins when someone becomes an admin, and
test messages you ask for.

Starting from nothing? [Send email from your own domain](../own-domain-email/) walks through
buying a domain, Amazon SES, the DNS records and the first test mail. Settings for other
providers (Resend, Brevo, Postmark, Gmail, Zoho) are in [Email providers](../email-providers/).

## Development: the log mailer

The default is `email.mailer = "log"`: nothing is sent. Each mail, with its link, is appended
to `mail.log` in the data folder (owner-only). Use it while you are testing on your own.
`doctor` warns when the log mailer is used together with a public tunnel, because nobody but you
would get their links.

## Production: SMTP

Manthan sends through any provider that offers SMTP. Amazon SES is the recommended choice for a
server that strangers sign up to: it is cheap, it has good deliverability once your domain is
verified, and it shows bounces and complaints.

```toml
[email]
mailer = "smtp"
from = "Manthan <no-reply@example.com>"   # a verified domain or address
reply_to = "Support <support@example.com>"  # optional: a mailbox that people read
product_name = "Manthan"                   # default; used in subjects and the wordmark
smtp.host = "email-smtp.eu-west-1.amazonaws.com"
smtp.port = 587                 # default
smtp.tls = "starttls"           # default; or "tls" (port 465), or "none" (loopback hosts only)
smtp.username = "<SMTP username from your provider>"
smtp.timeout = "10s"            # default: each SMTP step
```

`from` is checked when the server starts: it must be `Name <address>` or a bare address. The
domain of that address is also used for every `Message-ID`, so use the domain you verified with
your provider. Mails carry `Auto-Submitted: auto-generated`, so mail servers do not send
out-of-office answers back.

TLS is required: with `starttls`, a server that does not offer STARTTLS gets no mail at all
rather than mail in clear text. `none` is accepted only for a mail server on the same machine.

### Where the password goes

The SMTP password is a secret, so the server refuses it in the TOML file. Put it in a file that
only you can read and name the file in `MANTHAN_EMAIL__SMTP__PASSWORD_FILE` (or give the value
itself in `MANTHAN_EMAIL__SMTP__PASSWORD`). Never commit it to git.

```bash title="macOS and Linux"
mkdir -p ~/.config/manthan && chmod 700 ~/.config/manthan
read -rs -p "SMTP password: " pw && printf '%s' "$pw" > ~/.config/manthan/smtp-password && unset pw
chmod 600 ~/.config/manthan/smtp-password
export MANTHAN_EMAIL__SMTP__PASSWORD_FILE="$HOME/.config/manthan/smtp-password"
```

```powershell title="Windows (PowerShell)"
$dir = "$env:ProgramData\Manthan"
New-Item -ItemType Directory -Force $dir | Out-Null
$pw = Read-Host "SMTP password" -AsSecureString
[System.Net.NetworkCredential]::new('', $pw).Password | Set-Content -NoNewline "$dir\smtp-password"
icacls "$dir\smtp-password" /inheritance:r /grant:r "$($env:USERNAME):F" "SYSTEM:F" "Administrators:F"
[Environment]::SetEnvironmentVariable('MANTHAN_EMAIL__SMTP__PASSWORD_FILE', "$dir\smtp-password", 'User')
```

When the server runs as a service, set the variable in the service definition instead (see
[Run as a service](../../getting-started/run-as-service/)). Restart after changing mail settings:
`[email]` is read at start.

## How mails look

Every mail has a plain-text part and an HTML part with the same words and links: a text
wordmark with `email.product_name`, a thin rule in `email.accent`, dark text on a light ground.
Nothing is loaded from other sites (no images, fonts or tracking pixels), so mail clients show it
without "load remote content". Turn the HTML part off with the flag `email.html` (Settings →
Email → "Send a formatted (HTML) version"); the plain text stays.

## Delivery and retries

Mails are sent in the background, so a slow mail server never delays a request. A failure that
may pass is tried again with growing waits: no connection, a timeout, or a temporary refusal (a
`4xx` answer). A permanent refusal (`5xx`: an unverified sender, a wrong password, a rejected
recipient) is not retried, because trying again would not help and can hurt your sender
reputation.

```toml
[email]
send_timeout = "60s"          # one attempt at most, connection included
retry.attempts = 4            # tries per mail, the first included (1-10)
retry.initial_backoff = "5s"  # then 10s, 20s, ...
retry.max_backoff = "2m"
```

The server log says when a mail could not be sent and why (`connect`, `timeout`, `tls`, `auth`,
`temporary`, `rejected`, `invalid`), never to whom or with which link. Prometheus counts
`manthan_mail_sent_total` and `manthan_mail_failed_total{reason}`.

## Check that it works

1. **doctor.** `manthan-server --config <config> doctor` has an `smtp` check: it connects,
   negotiates TLS and signs in with your username and password, then disconnects. It sends no
   mail. A `[FAIL]` line says what to fix (host or port, TLS mode, credentials).
2. **A test message.** In the admin console, open **Settings** → **Email**. The top of the page
   shows the mailer, the server, the From address and how many mails were sent or failed since
   the server started. Under **Send a test email**, leave the address empty to send to yourself,
   or type another address, and press **Send test email**. The page says whether the mail server
   accepted the message, or what it refused and what to check.

   The same from a script, with an admin's access token:

   ```bash title="macOS and Linux"
   curl -s -X POST https://your-server.example/admin/email/test \
     -H "Authorization: Bearer $ACCESS_TOKEN" -H "Content-Type: application/json" -d '{}'
   ```

   ```powershell title="Windows (PowerShell)"
   Invoke-RestMethod -Method Post -Uri https://your-server.example/admin/email/test `
     -Headers @{ Authorization = "Bearer $env:ACCESS_TOKEN" } -ContentType 'application/json' -Body '{}'
   ```

   Test messages are limited to `email.test.per_hour` (5) per admin and recorded in the audit
   log as `email.test`. "Accepted" means the provider took the message; if it does not arrive,
   look in the spam folder and in the provider's sending log. With the log mailer the message is
   written to `mail.log`.

## Links in mails

Every link is built from `exposure.public_url` and `ui.base_path`, for example
`{public_url}/ui/reset-password#token=...`. Set `public_url` before you switch to SMTP, or people
get links they cannot open. The secret part of each link is after `#`, so browsers never send
it to the server or to other sites.

Link lifetimes: email verification `auth.email_verification.token_ttl` (24h), password reset
`auth.password.reset_token_ttl` (1h), invites as set when created. Both are on **Settings** →
**Email**.
