---
title: Two-step sign-in
description: Authenticator app codes and recovery codes after the password, how to require them for everyone or an organisation, and what to do when someone loses their phone.
sidebar:
  order: 11
---

Two-step sign-in asks for a six-digit code from an authenticator app (Google Authenticator,
1Password, Bitwarden, Aegis, Microsoft Authenticator and any other TOTP app) after the
password, or after a sign-in link, email code, provider or directory sign-in. A
[passkey](../passkeys/) counts as both steps on its own.

## Turn it on

1. Give the server a sealing key. The app secrets are stored encrypted with it, and so are
   the client secrets of [identity providers](../identity-providers/). Make one with
   `openssl rand -base64 32`, save it in a file only the server can read, and point the config
   at it:

   ```toml
   [secrets]
   sealing_key_file = "/etc/manthan/sealing.key"
   ```

   or set `MANTHAN_SECRETS__SEALING_KEY`. Restart the server. To rotate, put the new key first
   and keep the old one after it, separated by a comma: new secrets use the first key and old
   ones still open. Never lose the key: without it nobody can use their authenticator app, and
   the provider secrets must be typed again.
2. In **Settings** → **Sign-in methods** → **Two-step sign-in**, turn on **Authenticator
   apps** (flag `auth.mfa.totp.enabled`).

People then set it up on **Your account** → **Two-step sign-in**: they add the key to their
app (or open the link on the phone), type the code it shows, and save the recovery codes,
which are shown only once. `auth.mfa.recovery_codes` (10) sets how many they get.

## Require it

- **Everyone:** turn on **Everyone must use two-step sign-in** (`auth.mfa.required`). It is a
  targeted flag, so a rule can require it only for admins or for one plan.
- **One organisation:** an organisation admin can set **Require two-step sign-in** on the
  organisation; it applies to all its members.

Someone who must use it and has not set it up yet is walked through the setup right after the
first step of their next sign-in, and only then signed in.

## How the second step behaves

- The first step answers `202 mfa_required` with a `challenge_id`. The second step must follow
  within `auth.mfa.challenge_ttl` (5 minutes); five wrong codes use the challenge up, and the
  person starts again.
- A code works once: the same code cannot be used twice, even within its 30 seconds.
- Each recovery code works once. **Your account** → **New recovery codes** replaces them all.

## Lost phone

The person signs in with a recovery code, or with a passkey or a linked provider if they have
one, then turns two-step sign-in off and on again on **Your account** to move it to the new
phone. Turning it off needs a current code or the password, and is refused while
`auth.mfa.required` applies to the person.

The console has no button yet to remove someone else's authenticator app. Until it does, a
person with no recovery code and no other way in needs the server operator to remove the row
for their account from the `user_totp` table in the database.
