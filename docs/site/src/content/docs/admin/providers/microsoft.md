---
title: Microsoft and Entra ID
description: Set up "Continue with Microsoft" for personal and work accounts, or Microsoft Entra ID single sign-on for one organisation, with group mapping.
sidebar:
  order: 3
---

Two presets use the same app registration:

- **Microsoft** (`preset = "microsoft"`, flag `auth.providers.social.enabled`): personal
  Microsoft accounts and work or school accounts from any organisation, or a subset with
  `tenant`.
- **Microsoft Entra ID** (`preset = "entra"`, flag `auth.providers.oidc.enabled`): only your
  organisation's directory, with its groups. Choose this for company single sign-on.

Read [Identity providers](../../identity-providers/) first.

## In the Microsoft Entra admin center

1. **Identity** → **Applications** → **App registrations** → **New registration**.
2. **Supported account types**: for Entra ID choose **Accounts in this organizational
   directory only**; for the Microsoft preset choose the accounts you want (any
   organisation, and personal accounts if wanted).
3. **Redirect URI**: platform **Web**, `{public_url}/auth/callback/{slug}`, for example
   `https://manthan.your-server.example/auth/callback/entra`.
4. **Register**. On **Overview** copy the **Application (client) ID** and the **Directory
   (tenant) ID**.
5. **Certificates & secrets** → **New client secret**. Copy the **Value** (not the secret id).
   It expires: note the date and replace it in Manthan before then.
6. **Token configuration** → **Add optional claim** → **ID** → `email`. For groups:
   **Add groups claim** → **Security groups** (the groups arrive as object ids).
7. **API permissions**: `openid`, `email`, `profile` (Microsoft Graph, delegated) are enough.
   Grant admin consent if your tenant asks for it.

## In Manthan

1. Turn on the flag of the preset.
2. **Identity providers** → **Microsoft Entra ID (one organisation)** (or **Microsoft**) →
   paste the client id, the tenant id (Entra ID; for Microsoft it may stay `common`,
   or be `organizations`, `consumers` or a tenant id) and the secret.
3. Groups to organisation roles, in **Extra settings**:

   ```json
   {
     "group_roles": [
       { "group": "<group object id>", "org": "<org slug>", "role": "member" }
     ]
   }
   ```

Config file:

```toml
[auth.identity_providers.entra]
kind = "oidc"
preset = "entra"
display_name = "Contoso"
enabled = true
jit_provisioning = true
settings = { client_id = "00000000-0000-0000-0000-000000000000", tenant = "11111111-1111-1111-1111-111111111111" }
client_secret_file = "/etc/manthan/entra-client-secret"
```

Microsoft does not always send `email_verified`. If your directory's addresses are managed by
you, add `"trust_email": true` so that linking by verified email works; leave it off for the
multi-organisation Microsoft preset.

For provisioning accounts ahead of sign-in, see [SCIM with Entra ID](../../scim-entra/).

## Test it

Sign in from a private window with a directory account. If Microsoft shows `AADSTS50011`, the
redirect URI differs. If group roles do not apply, check that the ID token carries `groups`
(users in more than 200 groups get a link instead; assign groups to the app to stay under it).
