---
title: Invites and sign-up
description: Choose who can join Manthan Server, send invite links, run a waitlist, and limit email domains.
sidebar:
  order: 3
---

This page shows how to choose how people join, and how to invite them.

## Sign-up modes

The flag `auth.signup.mode` decides what happens when someone signs up **without** an invite:

| Mode | Without an invite | With an invite |
|---|---|---|
| `open` | an account is created on the plan in the flag `plans.open_signup` (default `free`) | the invite's role and plan |
| `approval` | the request goes on the waitlist; an admin approves it | the invite's role and plan |
| `invite_only` (default) | refused | the invite's role and plan |
| `closed` | refused | refused |

Change it without a restart, in the console (**Flags** → `auth.signup.mode`) or:

```bash
manthan-server --config <config> flags set auth.signup.mode open --note "public beta"
```

Related flags: `auth.invites.enabled` (default on), `auth.waitlist.enabled` (lets people join
the waitlist while the mode is `invite_only` or `closed`; default on),
`auth.email_verification.required` (default on: unverified people can sign in but cannot use
models or make keys), `auth.signup.email_domains_allow` and `auth.signup.email_domains_deny`
(lists of domains, for example `["example.test"]` to admit only your company), and
`auth.signup.per_ip_limit` (default 5 attempts per IP per hour).

## Invite someone

**In the console:** **Invites** → **New invite**. Choose the role (member or admin), plan,
number of uses, expiry, an optional email lock and a note, and **Create invite**. The link is
shown **once**: copy it and send it. It looks like
`{public_url}/ui/signup#invite=mki_...`.

**From the command line:**

```bash
manthan-server --config <config> admin invite --plan member --max-uses 1 --expires-in 7d \
  --email person@example.test --note "new teammate"
```

It prints the code and link once. `--role admin` needs `--email` and one use.

Rules:

- Expiry defaults to `auth.invites.default_expiry` (7 days) and may be at most
  `auth.invites.max_expiry` (30 days).
- An admin invite works only while the admin who made it is still an active admin.
- Revoke an unused invite on the **Invites** page.

## Let members invite

Set `auth.invites.who_can_invite` to `members`. Members then get an invites section on
**Your account**. Their invites always grant role `member` on the plan `plans.invited`, at most
`auth.invites.max_per_user` (5) may be active at once, and each allows at most
`auth.invites.member_max_uses` (1) uses. The server never mails member invites: the member
passes the link on.

## Waitlist

In `approval` mode, or when `auth.waitlist.enabled` is on, people can ask to join. Open
**Waitlist** to see pending requests:

- **Approve** creates a single-use invite locked to their email and mails it to them.
- **Deny** sends nothing.

## CAPTCHA

To slow down automated sign-ups, set the flag `auth.signup.captcha` to `turnstile` (Cloudflare
Turnstile). It needs the config keys `auth.turnstile.site_key` and the secret
`MANTHAN_AUTH__TURNSTILE__SECRET`. See [Sign-in and security](../sign-in/).
