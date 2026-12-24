---
title: Email
description: Configure how Manthan Server sends verification, password reset, invite and alert mails.
sidebar:
  order: 7
---

This page shows how to make the server deliver its mails. It sends email verification links,
password reset links, invites (from admins and waitlist approvals), a notice for every new API
key, and an alert to admins when someone becomes an admin.

## Development: the log mailer

The default is `email.mailer = "log"`: nothing is sent. Each mail, with its link, is appended
to `mail.log` in the data folder (owner-only). Use it while you are testing on your own.
`doctor` warns when the log mailer is used together with a public tunnel, because nobody but you
would get their links.

## Production: SMTP

```toml
[email]
mailer = "smtp"
from = "Manthan <manthan@example.test>"
smtp.host = "smtp.example.test"
smtp.port = 587                 # default
smtp.tls = "starttls"           # default; or "tls", or "none" (loopback hosts only)
smtp.username = "manthan@example.test"
smtp.timeout = "10s"            # default
```

Give the password through `MANTHAN_EMAIL__SMTP__PASSWORD` or a file named by
`MANTHAN_EMAIL__SMTP__PASSWORD_FILE`; it is refused in the TOML file. Restart after changing
mail settings.

Mails are sent in the background, so a slow mail server never delays a request.

## Links in mails

Every link is built from `exposure.public_url` and `ui.base_path`, for example
`{public_url}/ui/reset-password#token=...`. Set `public_url` before you switch to SMTP, or people
get links they cannot open. The secret part of each link is after `#`, so browsers never send
it to the server or to other sites.

Link lifetimes: email verification `auth.email_verification.token_ttl` (24h), password reset
`auth.password.reset_token_ttl` (1h), invites as set when created.

**Settings** → **Email** in the admin console explains which mailer is in use and changes the
two link lifetimes. The mailer itself (`[email]`) is set in the config file. The console cannot
send a test message yet.
