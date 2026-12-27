---
title: People
description: Create, change, disable and delete user accounts in Manthan Server.
sidebar:
  order: 2
---

This page shows how to add people directly, change their role or plan, and remove access.
To let people sign up themselves, see [Invites and sign-up](../invites-and-signup/).

## Roles

- **member**: uses models through the API and the web console, manages their own API keys.
- **admin**: everything a member can, plus the admin console and admin API. Admins need a
  verified email address.

Every time someone becomes an admin, by any route, the server writes a `user.admin_created`
audit entry, logs a warning and mails every other active admin.

## Add a person

**In the console:** **People** → **Add an account**: email, display name, role, plan. By
default a reset link is mailed so they choose their own password; you can also mark the email
address as confirmed.

**From the command line:**

```bash
manthan-server --config <config> admin create-user --email person@example.test --name "A. Person"
```

Without `--password-stdin` a password reset link is mailed (with the `log` mailer it is written
to `mail.log`). Add `--admin` for an admin and `--plan <name>` to pick a plan (default: the flag
`plans.invited`).

## Change a person

On **People**, search by email or name or filter by role, status and plan, then choose
**Manage** on a person. The panel that opens shows their usage today, keys and sign-ins; change
the role or plan and **Save**. Changing the role or status signs the person out everywhere. You
cannot demote or disable yourself or the last active admin.

Actions in the panel:

- **Mark email as confirmed**, if they have not confirmed it yet.
- **Sign out everywhere**: ends all of the person's sessions (their API keys keep working).
- **Revoke their keys**: revokes every active API key of the person (it asks first).
- **Send a reset link**: mails them a password reset link. From the command line:
  `manthan-server --config <config> admin reset-password --email person@example.test`.
- **Disable** / **Enable** the account.
- **Delete**: a soft delete (it asks first). The person can no longer sign in, and their
  sessions and API keys are revoked. Usage history stays.

A disabled person gets the same "Invalid email or password." answer as a wrong password.

## Erase personal data

`POST /admin/users/{user_id}/anonymise` deletes the account if needed and then removes the
email address, name, password and other personal data, keeping usage records without them. It
also removes linked provider accounts, passkeys, authenticator apps, chat memory and chat
settings. It cannot be undone. People can also do this themselves, together with deleting their
personal chats and files: see [Privacy requests](../privacy-requests/).

In the console it is **Erase personal data** at the end of a person's panel; type their email
address to confirm.

## Password rules

Passwords must be 8–128 characters by default (flags `auth.password.min_length`,
`auth.password.max_length`), and common breached passwords are refused (flag
`auth.password.breached_check`). Changing or resetting a password signs out the person's other
sessions; a reset also revokes all their API keys, and a change does so unless they untick
"Also revoke all my API keys".
