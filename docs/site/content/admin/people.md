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

**In the console:** **Users** → **New user**: email, display name, role, plan. You can set a
password or have a reset link mailed so they choose their own.

**From the command line:**

```bash
manthan-server --config <config> admin create-user --email person@example.test --name "A. Person"
```

Without `--password-stdin` a password reset link is mailed (with the `log` mailer it is written
to `mail.log`). Add `--admin` for an admin and `--plan <name>` to pick a plan (default: the flag
`plans.invited`).

## Change a person

On **Users**, filter by email or name, change the role, plan or status (active or disabled) in
the row, and **Save**. Changing the role or status signs the person out everywhere. You cannot
demote or disable yourself or the last active admin.

Row actions:

- **Sign out**: ends all of the person's sessions (their API keys keep working).
- **Reset link**: mails them a password reset link. From the command line:
  `manthan-server --config <config> admin reset-password --email person@example.test`.
- **Delete**: a soft delete. The person can no longer sign in, and their sessions and API keys
  are revoked. Usage history stays.

A disabled person gets the same "Invalid email or password." answer as a wrong password.

## Erase personal data

`POST /admin/users/{user_id}/anonymise` deletes the account if needed and then removes the
email address, name, password and other personal data, keeping usage records without them. It
cannot be undone.

:::note[Coming in a later release]
The web console does not offer this action, or a list of another person's API keys, yet. Use
the admin API (`/admin/users/{user_id}/anonymise`, `/admin/users/{user_id}/api-keys`,
`DELETE /admin/api-keys/{key_id}`) with an admin access token.
:::

## Password rules

Passwords must be 8–128 characters by default (flags `auth.password.min_length`,
`auth.password.max_length`), and common breached passwords are refused (flag
`auth.password.breached_check`). Changing or resetting a password signs out the person's other
sessions; a reset also revokes all their API keys, and a change does so unless they untick
"Also revoke all my API keys".
