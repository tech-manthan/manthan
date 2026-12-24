---
title: Create the first admin and sign in
description: Create the first admin account from the command line and sign in to the web console.
sidebar:
  order: 7
---

By the end of this page you will have an admin account and be signed in to the web console.
The first admin is always created from the command line on the server machine: the default
sign-up mode is `invite_only`, so nobody can sign up through the web until an admin invites them.

## 1. Create the admin

Pick one of the two ways. `admin@example.test` stands for your own address.

**With a password you type now** (macOS and Linux). `read -rs` keeps the password off the screen
and out of your shell history:

```bash title="macOS and Linux"
read -rs PW && printf '%s\n' "$PW" | \
  manthan-server --config <config> admin create-user --email admin@example.test --admin --password-stdin
unset PW
```

```powershell title="Windows (PowerShell)"
$pw = Read-Host -AsSecureString "Password"
[Net.NetworkCredential]::new('', $pw).Password |
  manthan-server --config <config> admin create-user --email admin@example.test --admin --password-stdin
Remove-Variable pw
```

**With a reset link** (any OS). Leave out `--password-stdin` and the server sends a password
reset link instead:

```bash
manthan-server --config <config> admin create-user --email admin@example.test --admin
```

With the default mailer (`email.mailer = "log"`) nothing is sent: the mail, with its link, is
appended to `mail.log` in the data folder. Open that link in a browser to set the password.

Other options: `--name` (display name) and `--plan` (default: the plan in the flag
`plans.invited`, which is `member`). An account made here has a verified email address, which
admins need.

The command prints `created usr_... <admin@example.test> as Admin`. It runs against the
database directly, so the server does not have to be running.

:::tip[Locked out?]
Running `admin create-user ... --admin` again with another address is also the way back in if
you lose access to every admin account. `admin reset-password --email <address>` sends a reset
link for an existing account.
:::

## 2. Open the web console

The web console is served at `{public_url}/ui` (the path is the config key `ui.base_path`,
default `/ui`). `/` redirects there.

- On the server machine, before you go public: `http://<server.bind>/ui`, for example
  `http://127.0.0.1:8080/ui` with the default bind.
- After you go public: `https://your-server.example/ui`, where the address is your
  `exposure.public_url`.

If you see a placeholder page that only says "Manthan", the console was not built into the
binary; see the install page for your OS.

## 3. Sign in

Go to `/ui/login`, enter the email and password, and sign in. As an admin you see the
**Overview** and the admin sections: **Models** (on this server, catalog, aliases), **Usage**,
**People** (people, invites and waitlist, plans) and **Settings** (general, sign-in methods,
email, appearance, feature flags, audit log). Every account, admin or not, also has **Your account**
(`/ui/account`) for its own API keys, invites and password.

Forgot the password? The login page has a "forgot password" form that mails a reset link.

## Next

[Make your first API key](../first-api-key/), then invite your team:
[Invites and sign-up](../../admin/invites-and-signup/).
