---
title: Server front page
description: The public page at the root of your server, its flags, exactly what it makes public, and where signed-in users go.
sidebar:
  order: 15
---

When someone opens your server's address without being signed in, they see its **front page**:
a short public page about your server, in your own theme. It shows:

- your organisation's name and logo (from the theme) and a one-line description;
- how to get access, following your sign-up mode (see below), and a **Sign in** link;
- the models a new account can use, with their state (ready, starting, starts on first request);
- the base URL (`public_url` + `/v1`) with a **Copy** button, and Python, JavaScript and curl
  examples that use it;
- a status strip: whether `/healthz` and `/readyz` answer, how many models are ready, and when
  the page last checked (every 30 seconds);
- a **Docs** link, only while the documentation site is on (`features.docs`);
- a small "Runs on Manthan" line in the footer.

It works on phones as well as desktops, and in light and dark mode. Visitors can pick
**System**, **Light** or **Dark** with the **Theme** button in the header; see
[Appearance and branding](../appearance/#each-persons-own-light-or-dark-choice).

## Signed-in users go to the console

The front page is part of the web console. When a signed-in user opens `/`, the console
recognises their session and opens straight away: admins land on the Overview, members on API
keys. Only visitors who are not signed in see the front page.

To look at the page while you are signed in (for example after changing the description or the
theme), open `/ui/welcome` (your `ui.base_path` followed by `/welcome`).

## The access card

| Sign-up mode (`auth.signup.mode`) | Waitlist (`auth.waitlist.enabled`) | The card shows |
|---|---|---|
| `invite_only` | on | **Get access**: an email field and **Join the waitlist** |
| `invite_only` | off | **Get access**: access is by invite, no form |
| `approval` | (always) | **Request access**: an email field; an admin approves each request |
| `open` | | **Create an account**, which opens the sign-up page |
| `closed` | on / off | **Sign-up is closed**, with the waitlist form while the waitlist is on |

Requests and waitlist entries appear in **People → Invites**, as from the sign-up page. When a
CAPTCHA is required for sign-up (`auth.signup.captcha`), the card links to the sign-up page,
which shows the CAPTCHA, instead of posting the form itself.

## Flags

All of them take effect at once, without a restart. Change the last three in **Settings →
Appearance** (the **Front page** section, with an **Open the front page** link to check the
result), any of them in **Settings → Feature flags**, or with the CLI:

```sh
manthan-server --config <config> flags set ui.brand.description '"Private models for the research group."'
```

| Flag | Default | What it does |
|---|---|---|
| `features.front_page` | on | Serve the front page at `/`. Off: `/` sends everyone to the console (the sign-in page when signed out), and `GET /public/info` answers 404 |
| `ui.brand.description` | empty | The line under the name. Plain text, one line, at most 200 characters. Empty: no line |
| `ui.front_page.show_models` | on | List model names publicly. Off: the models section is hidden and no model name leaves the server |
| `ui.front_page.show_powered_by` | on | The "Runs on Manthan" footer line |

:::note
Admins may turn the "Runs on Manthan" line off. It is part of making the server fully your own
brand, together with the theme's name, logo and colours.
:::

The name and logo are not flags of their own: they come from the theme, the same one the
sign-in pages and the console use. See [Appearance and branding](../appearance/).

## What is public

The page gets its data from `GET /public/info`, which needs no sign-in and gives everyone the
same answer:

| Field | Meaning |
|---|---|
| `description` | `ui.brand.description` |
| `signup_mode`, `waitlist_enabled` | the sign-up mode, and whether the waitlist is open (the same as `GET /auth/config`) |
| `base_url` | `public_url` + `/v1` |
| `docs_enabled` | `features.docs` |
| `show_powered_by` | `ui.front_page.show_powered_by` |
| `models` | only while `ui.front_page.show_models` is on: name, capabilities and state of each model a new account (plan `plans.open_signup`) can use. Aliases are left out |

Nothing else is published: no keys or secrets, no users or user counts, no internal addresses,
ports or file paths, and no context sizes or backend details. `/healthz` and `/readyz`, which the
status strip reads, were already public; `/readyz` names only the failing check, never a model.

`GET /public/info` is limited to 60 requests per minute per client address (IPv6: per /64); past
that it answers 429 with `Retry-After`.

## Turning it off

Set `features.front_page` to off. `/` then redirects to the console as before. With
`features.admin_ui` off, `/` answers 404 either way, because the front page is part of the
console.
