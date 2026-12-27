---
title: Privacy requests
description: Let people download their own data and delete their own account from the account page, what each one covers, and how to handle requests by hand.
sidebar:
  order: 34
---

People can ask for a copy of their data, or for their account to be deleted, without writing to
you: both can be done on **Your account**. Each is a [feature flag](../feature-flags/), off by
default, so you choose when to offer them.

| Flag | What it turns on |
|---|---|
| `features.account_export` | **Download my data** on the account page (`POST /v1/me/export`) |
| `features.account_delete` | **Delete my account** on the account page (`POST /v1/me/delete`) |

## Turn them on

1. Open **Settings** → **Feature flags** in the console.
2. Find `features.account_export`, switch it on, and save.
3. Find `features.account_delete`, switch it on, and save.

Or in `manthan.toml`:

```toml
[flags.features]
account_export = true
account_delete = true
```

The account page shows a **Your data** section as soon as one of them is on. Update your
privacy policy to say that requests can be made there.

## Download your data (for the person)

1. Sign in and open **Your account** (the menu at the top right).
2. Scroll to **Your data**, or pick **Your data** in the list on the left.
3. Select **Download my data**. The browser saves `account-export.json`.

The file is JSON and holds:

- the profile (email, name, role, plan, when the account was made, today's usage);
- the light, dark or system choice;
- sign-in methods: linked provider accounts (provider, email, groups, dates), passkeys (names
  and dates) and whether an authenticator app is set up;
- API keys: names, prefixes, scopes, dates. **Never the keys themselves**;
- sessions: where and when each sign-in started, with the browser's user agent and the IP;
- usage per model since the start (requests and tokens), as far back as usage is kept
  (`privacy.usage_retention_days`);
- the organisations they belong to and their role;
- personal chats with every message and artifact, personal projects, the metadata of personal
  files, what the chat remembers and the chat settings.

It never holds secrets: no password hash, key hash, passkey public key or authenticator secret.
Chats, projects and files made **in an organisation** belong to the organisation and are not in
the file; the organisation's owners and admins can export those.

One person can start at most 5 exports an hour; after that the answer is 429 with
`Retry-After`. Each export is audited as `user.export`.

## Delete your account (for the person)

1. Sign in and open **Your account** → **Your data**.
2. Read the warning, then type your account's email address in the box (capital letters do not
   matter). The button stays off until the address matches.
3. Select **Delete my account**.
4. If you signed in more than a few minutes ago (`auth.session.reauth_window`, default 5
   minutes), the page asks for your password. Type it and select **Delete my account** again. If
   you have no password (passkey or provider sign-in only), sign out, sign in again, and repeat
   from step 1.
5. You are signed out and back on the sign-in page.

What happens:

- the account is deleted at once: every session ends and every API key stops working;
- personal chats (with their share links), projects, files, chat memory and chat settings are
  deleted;
- linked provider accounts, passkeys and authenticator apps are removed;
- the email address and name are replaced with `deleted-<id>`, and the password is removed, as
  an admin's **Erase personal data** does ([People](../people/#erase-personal-data));
- usage history stays, without personal details, so totals still add up.

It cannot be undone. Two cases are refused with a message:

- **The only owner of an organisation.** Make someone else an owner (or delete the
  organisation) first: 409 `last_owner` names the organisations.
- **The last active admin.** Make someone else admin first: 422 `invalid_state_change`.

The audit log shows `user.delete` and `user.anonymise` for the account, with
`"self_service": true`.

## Requests by hand

While the flags are off, or when someone cannot sign in any more, handle the request yourself:

- **A copy of the data:** admins cannot sign in as someone else, so collect it from the console
  (**People** → the person, **Usage**, **Settings** → **Audit log**) or the admin API, and send
  it to the address on the account.
- **Deletion:** **People** → the person → **Erase personal data**
  (`POST /admin/users/{user_id}/anonymise`). It removes the account's sign-in methods, chat
  memory and personal details as self-service deletion does, but not their personal chats,
  projects and files; ask the person to delete those first if they still can, or turn on
  `features.account_delete` so people can do it all at once.
