---
title: SCIM provisioning
description: Let Okta, Microsoft Entra ID or any SCIM 2.0 client add, update and remove the members and teams of an organisation.
sidebar:
  order: 17
---

This page shows how an identity provider can keep an organisation's members and teams in step
with your company directory, using SCIM 2.0. People assigned to the Manthan app in the directory
become members; people removed or deactivated there stop being members at once. Directory groups
become teams.

There are step-by-step guides for [Okta](../scim-okta/) and
[Microsoft Entra ID](../scim-entra/). Any other SCIM 2.0 client works the same way; this page has
the details it needs.

## Before you start

- The server must be reachable from the identity provider over HTTPS at its `public_url`
  (for example through Tailscale Funnel or your own domain; see
  [Go public](../../getting-started/go-public/)). Cloud identity providers cannot reach a server
  that is only on your network.
- In **Settings** → **Feature flags**, turn on `orgs.enabled` and `orgs.scim.enabled`.
- The organisation exists ([Organisations and roles](../organisations/)) and you are an admin or
  owner of it.

## Create a SCIM token

Each organisation has its own tokens; a token can only see and change its own organisation.

In the console:

1. Open **Organisations**, then the organisation, then the **SCIM tokens** tab.
2. Select **New token**, give it a name (for example the identity provider's) and select
   **Create token**.
3. Copy the token now: it is shown only once. Tick that you saved it and select **Done**.

The tab also shows the base URL to give the identity provider, lists the tokens (name, first
characters, last use) and has **Revoke** for each.

Or with the API:

```bash
curl -s https://<your public URL>/v1/orgs/<org_id>/scim-tokens \
  -H "authorization: Bearer $YOUR_TOKEN" -H "content-type: application/json" \
  -d '{"name": "Okta"}'
```

The answer has `"token": "mks_…"`. **It is shown only once**: paste it into the identity provider
now. `GET /v1/orgs/<org_id>/scim-tokens` lists tokens (name, first characters, last use);
`DELETE /v1/orgs/<org_id>/scim-tokens/<token_id>` revokes one at once. Make a new token and
revoke the old one to rotate.

## What to give the identity provider

| Setting | Value |
|---|---|
| Base URL (tenant URL, connector base URL) | `https://<your public URL>/scim/v2` |
| Authentication | HTTP header, `Authorization: Bearer mks_…` |
| Unique user identifier | `userName`, the person's email address |
| Supported | Create, update and deactivate users; push groups and their members |

## What Manthan does with each request

| The identity provider… | Manthan… |
|---|---|
| creates a user | finds the account by email (the primary email, else `userName`) or creates one without a password, and adds it to the organisation as a `member` |
| updates a user | stores `externalId`; the account's own name and email stay as they are |
| sets `active` to false, or deletes the user | removes the membership, team memberships and the person's API keys for the organisation; the account stays ([When someone leaves](../organisations/#when-someone-leaves-or-is-removed)) |
| sets `active` to true again | adds the person back |
| creates a group | creates a team with that name |
| adds or removes group members | adds or removes team members (only members of the organisation) |
| deletes a group | deletes the team |

People created by SCIM have no password. They sign in through your organisation's single
sign-on, a magic link, or **Forgot password** ([Sign-in methods](../sign-in/)). Roles above
`member` are given in Manthan, not by the directory.

Filters supported on `GET /Users` and `GET /Groups`: `userName eq "…"`, `externalId eq "…"` and
`displayName eq "…"`. Other filters get 400 with `scimType: invalidFilter`. Bulk operations,
sorting and ETags are not supported (`GET /scim/v2/ServiceProviderConfig` says so).

## Any other SCIM client

Check the connection with the token:

```bash
curl -s https://<your public URL>/scim/v2/ServiceProviderConfig -H "authorization: Bearer mks_…"
```

Provision someone, find them and deactivate them:

```bash
curl -s https://<your public URL>/scim/v2/Users -H "authorization: Bearer mks_…" \
  -H "content-type: application/scim+json" \
  -d '{"schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
       "userName": "ada@example.com", "displayName": "Ada Lovelace",
       "externalId": "00u1", "active": true}'

curl -s 'https://<your public URL>/scim/v2/Users?filter=userName%20eq%20%22ada%40example.com%22' \
  -H "authorization: Bearer mks_…"

curl -s -X PATCH https://<your public URL>/scim/v2/Users/<id> -H "authorization: Bearer mks_…" \
  -H "content-type: application/scim+json" \
  -d '{"schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
       "Operations": [{"op": "replace", "value": {"active": false}}]}'
```

## When something goes wrong

| Answer | Meaning |
|---|---|
| 401 | The token is wrong, revoked, or its organisation was deleted. Make a new token |
| 403 | `orgs.enabled` or `orgs.scim.enabled` is off |
| 404 | The user or group is not in this token's organisation |
| 409 `uniqueness` | The person is already a member, or a team has this name |
| 409 `mutability` | The person is the organisation's last owner; make someone else owner first |

Every change made through SCIM is in the audit log as `org.scim.*`, with the token's id.
