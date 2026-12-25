---
title: Sign-in by email
description: A one-time sign-in link or a six-digit code by email instead of a password, with its limits.
sidebar:
  order: 13
---

People can sign in without a password: they type their address on **Sign in** →
**Email me a sign-in link**, and get either a link that signs them in or a six-digit code to
type on the page. Both need [working email](../email/).

## Turn it on

In **Settings** → **Sign-in methods**:

- **Sign-in link by email** (`auth.providers.magic_link.enabled`): the email holds a link to
  `{public_url}/ui/login/email#token=…` that works once.
- **Sign-in code by email** (`auth.providers.email_code.enabled`): the email holds a code,
  handy when the email opens on another device than the browser.

With both on, the page sends a link and offers **Send a code instead**.

## Limits

| Setting | Default | What it does |
|---|---|---|
| `auth.providers.email_login.ttl` | 15 min | How long a link or code works. |
| `auth.providers.email_code.max_attempts` | 5 | Wrong codes before the code stops working. |
| `auth.providers.email_login.per_address_per_hour` | 5 | Emails to one address per hour. |
| (fixed) | 30 per hour | Requests from one client address. |

The answer is the same whether or not the address has an account, so the page cannot be used
to find out who is registered; only active accounts get mail. Email sign-in does not make new
accounts. If the person has [two-step sign-in](../two-step-sign-in/), the code from their app
is still asked for.
