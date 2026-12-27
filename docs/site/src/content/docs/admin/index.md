---
title: Administration
description: Where admins manage people, models, limits and settings in Manthan Server.
sidebar:
  order: 1
---

This section is for the people who run a Manthan Server: who may join, which models they get,
how much they may use, and how the server is kept healthy.

## Three ways to administer

| Tool | Where | Notes |
|---|---|---|
| Web console | `{public_url}/ui/admin` | Overview, Models (on this server, catalog, aliases), Usage, People (people, invites and waitlist, plans), Settings (general, sign-in methods, email, appearance, feature flags, audit log). Needs an admin account with a verified email. Works on a phone |
| `manthan-server` commands | on the server machine | `admin`, `flags`, `models`, `migrate`, `db copy`, `doctor`, `config show`. Work on the database directly, need no account, and are audited as `cli` |
| Admin API | `{public_url}/admin/...` | JSON, for scripts. Needs a signed-in admin's access token; **API keys are never accepted** on `/admin/*`. Described in the generated API reference |

## Pages

- [People](people/): accounts, roles, disabling and deleting.
- [Invites and sign-up](invites-and-signup/): who can join and how.
- [Models](models/): loading, memory, aliases and who may use which model.
- [Plans and quotas](plans-and-quotas/): rate and token limits.
- [Usage and audit](usage-and-audit/): what was used, and who changed what.
- [Privacy requests](privacy-requests/): people download their data and delete their account.
- [Email](email/): sending invite, verification and reset mails.
- [Sign-in and security](sign-in/): passwords, sessions, throttling, CAPTCHA, device login.
- [Appearance and branding](appearance/): your name, logo and colours, and the front page.
- [Feature flags](feature-flags/): changing settings while the server runs.
- [Backups](backups/) and [Upgrades](upgrades/).
- [Move from SQLite to PostgreSQL](sqlite-to-postgres/): copy the database with `db copy`, switch
  the config, and roll back if needed.
- [Run several servers](several-servers/): replicas on one PostgreSQL and one [Valkey](valkey/), and
  [upload storage](file-storage/) in an S3-compatible bucket.
