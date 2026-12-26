---
title: Sign-in and security
description: How sign-in, sessions, login throttling, CAPTCHA and device login work, and the settings that control them.
sidebar:
  order: 10
---

This page explains how people sign in and how the server protects accounts, so you can tune it
and answer questions from your users.

## Ways to sign in

Each method has its own flag, and the sign-in page shows only the ones that are on:

| Method | Flag | Page |
|---|---|---|
| Email and password | `auth.providers.password.enabled` (on) | this page |
| Passkeys | `auth.providers.passkey.enabled` | [Passkeys](../passkeys/) |
| Sign-in link or code by email | `auth.providers.magic_link.enabled`, `auth.providers.email_code.enabled` | [Sign-in by email](../email-sign-in/) |
| Google, GitHub, Microsoft, Apple, GitLab | `auth.providers.social.enabled` | [Identity providers](../identity-providers/) |
| Company single sign-on (OpenID Connect) | `auth.providers.oidc.enabled` | [Identity providers](../identity-providers/) |
| LDAP and Active Directory | `auth.providers.ldap.enabled` | [LDAP and Active Directory](../providers/ldap/) |
| Second step: authenticator app | `auth.mfa.totp.enabled`, `auth.mfa.required` | [Two-step sign-in](../two-step-sign-in/) |

## Sign-in in the browser

People sign in at `{public_url}/ui/login` with email and password. A session keeps them signed
in for up to `auth.session.refresh_idle_ttl` (30 days) without use, and at most
`auth.session.refresh_max_lifetime` (90 days) in all. The flag `auth.providers.password.enabled`
turns password sign-in and sign-up off.

Programs that cannot use the browser use API keys. A script can also sign in with
`POST /auth/login` and `"token_delivery": "body"` to get an access token and refresh token in
the response instead of cookies.

## Throttling

Failed sign-ins slow down; they never lock the real owner out:

- After `auth.login.max_failures_per_account` (5) failures for one account, further tries
  from the IPs that failed wait `auth.login.lockout_base` (30 s), doubling up to
  `auth.login.lockout_max` (15 min). `auth.login.backoff_scope = "account"` applies the wait to
  every IP instead.
- One IP gets `429 too_many_attempts` after `auth.login.max_failures_per_ip` (20) failures in
  `auth.login.ip_window` (15 min).
- After `auth.login.max_failures_per_account_global` (50) failures for an account from all IPs
  in 24 hours, signing in to it needs a CAPTCHA (when one is configured).

Counters are kept in memory and reset when the server restarts.

## CAPTCHA (Cloudflare Turnstile)

Turnstile is free. You need a Cloudflare account; your site does not have to use Cloudflare.

1. Create the widget. Sign in at `dash.cloudflare.com`, open **Turnstile** in the left menu
   (under **Application security** on newer dashboards), and choose **Add widget** (or
   **Add widget manually**). Fill in:
   - **Widget name**: anything you will recognise, such as `Manthan Server`.
   - **Hostnames**: the host of your `public_url`, without `https://` or a path (for example
     `chat.example.com`). Add `localhost` too only if you test sign-up on your own machine.
   - **Widget mode**: **Managed** (Cloudflare shows a check box only when it is unsure).
   - Leave pre-clearance off, then choose **Create**.

   The next page shows a **Site key** (public; it goes in the page) and a **Secret key**
   (private). You can open them again later from the widget's settings.
2. Give the server the keys. The site key goes in the config file; the secret goes in a file
   only the server's account can read, never in the config file or in git:

   ```sh
   # Copy the Secret key in Cloudflare (click the field), then:
   pbpaste > ~/.manthan/turnstile-secret      # Linux: paste it with your editor instead
   chmod 600 ~/.manthan/turnstile-secret
   ```

   ```toml
   [auth.turnstile]
   site_key = "<site key>"
   secret_file = "<absolute path to the secret file>"
   ```

   Instead of `secret_file` you can set `MANTHAN_AUTH__TURNSTILE__SECRET_FILE` (a path) or
   `MANTHAN_AUTH__TURNSTILE__SECRET` (the value). Restart the server.
3. Set the flag `auth.signup.captcha` to `turnstile` to require it on sign-up and the waitlist.
   Sign-in asks for it only past the global failure limit above.
4. Check it works: open the sign-up page (`{public_url}/ui/signup`, or the waitlist form) in a
   private window. The Turnstile box shows above the button and turns into a tick. Sign up with a
   test address: it goes through. If the box never shows, check that `GET /auth/config` answers
   `"captcha": {"provider": "turnstile", "site_key": "<site key>", ...}` and that the widget's
   hostname list in Cloudflare holds your public host. If sign-up answers `captcha_failed`,
   either Cloudflare refused the token (a wrong secret, or a host missing from the widget's
   list) or the server could not reach `challenges.cloudflare.com`; only the second writes
   "could not check a CAPTCHA token" to the server log. `manthan-server doctor` should no
   longer warn about a missing CAPTCHA.

`doctor` warns when the server is public without a CAPTCHA.

To change the secret (for example after it was shown somewhere it should not be), open the
widget in Cloudflare, choose **Rotate secret key**, write the new value to the same file and
restart. To turn CAPTCHA off again, set `auth.signup.captcha` to `off`.

## Device login

The device login (RFC 8628) lets a program on another device, such as the `manthan` CLI, sign
in after the person approves a short code at `{public_url}/ui/device`. Approving shows where the
request came from; only approve a code you started yourself. Flags: `auth.device_flow.enabled`
(on), `auth.device_flow.code_ttl` (10 min), and `auth.device_flow.allow_admin` (off: device
sessions cannot use the admin API). Device sessions can never create API keys or invites. The
accepted client ids are the config key `auth.device_flow.client_ids` (default `["manthan-cli"]`).

## API keys

Keys start with `mk_live_`. They are shown once, can be limited to scopes and given an expiry,
and are revoked on **Your account** (or by an admin: **People** → **Manage** → **Revoke their
keys**). The flag
`auth.api_keys.enabled` is a kill switch: off, every key stops working at once. A password
reset revokes all the person's keys.

## Sign-in keys and the JWT signing key

The server signs short-lived access tokens (`auth.session.access_ttl`, 15 min at most) with an
Ed25519 key in the data folder (`auth.jwt.key_file`, generated on first start). To rotate it, see
`docs/ops/hosting.md` § "Rotate the JWT signing key" in the source repository.

## In the console

**Settings** → **Sign-in methods** turns each sign-in method on or off, sets two-step
sign-in, adds and edits identity providers, decides whether admins may sign in on a device,
whether people must confirm their email address, and the sign-up check
(`auth.signup.captcha`). People manage their own two-step sign-in, passkeys and linked
sign-ins on **Your account**.
