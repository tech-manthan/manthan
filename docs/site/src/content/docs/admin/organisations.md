---
title: Organisations and roles
description: Put people into organisations and teams, give them roles, bind API keys to an organisation, and what happens when someone leaves.
sidebar:
  order: 16
---

This page shows how to group people into **organisations** (a company, a class, a project
group) and **teams** inside them, what each role may do, and how requests and usage are
counted per organisation.

Organisations are optional. Everything a person does without naming an organisation is their
own personal use, exactly as before. A person can be in several organisations.

## Turn organisations on

Organisations are off by default. In the admin console, **Settings** → **Feature flags**:

| Flag | Default | What it does |
|---|---|---|
| `orgs.enabled` | off | Turns organisations, members, teams and their routes on |
| `orgs.self_create` | off | Lets any signed-in person create an organisation (server admins always can) |
| `orgs.max_owned` | 5 | Most organisations one person may own (does not limit server admins) |
| `orgs.budgets.enabled` | off | Enforces each organisation's monthly token budget ([Plans and quotas](../plans-and-quotas/#organisation-budgets)) |
| `orgs.budgets.alert_email` | off | Also emails the owners and admins when the budget alert fires |
| `orgs.scim.enabled` | off | Lets identity providers add and remove members ([SCIM provisioning](../scim/)) |

While `orgs.enabled` is off, every organisation route answers 403 `feature_disabled`, the
`X-Manthan-Org` and `X-Manthan-Team` headers are ignored, and API keys bound to an organisation
stop working.

## In the console

While `orgs.enabled` is on, the console shows **Organisations** in the top navigation, for
everyone who is signed in. What each person can do there follows their role in each
organisation (see [Roles](#roles)): viewers and members see the pages, and the buttons to change
things appear only for admins and owners.

- **Organisations** lists the organisations you are in, with your role. A server admin also sees
  **Every organisation on this server**; they can open one only if they are a member of it.
- **New organisation** (server admins, and everyone while `orgs.self_create` is on): give a name
  and a short name (the slug, suggested from the name). A server admin may fill in
  **Owner's email** to make it for someone else, whose account must already exist; left empty,
  you own it yourself.
- Open an organisation for its tabs:
  - **Members**: everyone in it, their role and how they joined. Admins use **Add member**
    (email of an existing account and a role), change a role in the **Role** list and
    **Remove** people. Admins can give roles up to admin; only owners make, change or remove
    owners. Everyone has **Leave** on their own row.
  - **Teams**: teams and how many people are in each. **Members** opens a team's people. Admins
    use **New team**, **Edit** and **Delete**, and add or remove a team's members there (only
    members of the organisation can be added). Teams from SCIM are marked **SCIM**.
  - **SCIM tokens** (admins and owners): see [SCIM provisioning](../scim/). **New token** shows
    the token once; copy it into your identity provider, tick that you saved it, then **Done**.
    **Revoke** stops a token at once. If `orgs.scim.enabled` is off, the tab says so.
  - **Settings** (admins and owners): name, short name, whether members must use a second
    sign-in step, the monthly token budget and the alert percentage. Owners also see
    **Delete organisation**, which asks you to type the short name first.

Everything below can also be done with the API.

## Create an organisation

In the console: **Organisations → New organisation**. With the API, a server admin creates one
for someone else with `POST /admin/orgs`; the owner's account must already exist:

```bash
curl -s https://<your public URL>/admin/orgs \
  -H "authorization: Bearer $ADMIN_TOKEN" -H "content-type: application/json" \
  -d '{"slug": "acme", "name": "Acme Ltd", "owner_email": "lead@acme.example"}'
```

With `orgs.self_create` on, anyone signed in can create one with `POST /v1/orgs` (without
`owner_email`) and becomes its owner. The slug is 2 to 40 lowercase letters, digits and dashes,
and must be unused.

## Roles

Every member has one role in each organisation:

| What they may do | viewer | member | admin | owner |
|---|---|---|---|---|
| See the organisation, its members and teams | yes | yes | yes | yes |
| Use models in the organisation; create API keys for it | | yes | yes | yes |
| See its usage; rename it; set its budget; manage members up to admin, teams and SCIM tokens | | | yes | yes |
| Open and export chats, projects and files made in it, also those of people who left (each read is in the audit log) | | | yes | yes |
| Make or remove owners; delete the organisation | | | | yes |

Nobody can give a role above their own. The last owner cannot leave, be removed or be demoted
(409 `last_owner`): make someone else owner first. Someone who is not a member gets 404 for
every route of the organisation, so organisation ids cannot be probed; a member whose role is too
low gets 403 `org_role_required`.

A server admin has no special rights inside an organisation's own routes; they manage
organisations through `/admin/orgs` and can set an organisation's **plan** with
`PATCH /v1/orgs/{org_id}` (`plan_id`) as a member of it.

## Members and teams

In the console these are the **Members** and **Teams** tabs of an organisation. With the API:

| Task | Route | Who |
|---|---|---|
| List members | `GET /v1/orgs/{org_id}/members` | any member |
| Add someone by email (the account must exist) | `POST /v1/orgs/{org_id}/members` with `{"email", "role"}` | admin |
| Change a role | `PATCH /v1/orgs/{org_id}/members/{user_id}` with `{"role"}` | admin; owners for owners |
| Remove someone, or leave | `DELETE /v1/orgs/{org_id}/members/{user_id}` | admin, or the member themself |
| Teams | `GET`/`POST /v1/orgs/{org_id}/teams`, `PATCH`/`DELETE …/teams/{team_id}` | admin to change |
| Team members | `GET`/`POST …/teams/{team_id}/members`, `DELETE …/members/{user_id}` | admin to change |

Only members of the organisation can be put in its teams. Every change is in the audit log
(`org.*` actions).

## Use models in an organisation

A request acts in an organisation in one of two ways:

- **An API key bound to it.** Create the key with `org_id`:
  `POST /v1/me/api-keys` with `{"name": "ci", "org_id": "org_…"}`. Every request with this key
  acts in that organisation.
- **A header**, with a signed-in session (the web UI or the CLI): `X-Manthan-Org: org_…`.

Add `X-Manthan-Team: team_…` to count the request against one of your teams in that
organisation. A request in an organisation uses the organisation's plan when it has one,
otherwise your own, and counts towards the organisation's budget. Its usage record carries the
organisation and team.

## When someone leaves or is removed

Everything a person made in an organisation belongs to the organisation. When they leave, are
removed, or are deprovisioned by the identity provider:

- their membership and team memberships end at once;
- their API keys bound to the organisation are revoked, and every request that names the
  organisation is refused;
- they can no longer open, continue, share, export or delete the chats, projects and files they
  made there;
- owners and admins of the organisation keep those and can read and export them; each such read
  is recorded in the audit log;
- their account, their personal chats and their personal API keys are untouched.

## Delete an organisation

An owner deletes it in the console (**Settings → Delete organisation**) or with
`DELETE /v1/orgs/{org_id}`. It disappears from every route at once, and
its API keys and SCIM tokens stop working. Usage records stay, so server totals remain correct.
