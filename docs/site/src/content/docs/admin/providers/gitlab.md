---
title: GitLab
description: Set up "Continue with GitLab" for GitLab.com or your own GitLab, with groups to organisation roles.
sidebar:
  order: 5
---

Read [Identity providers](../../identity-providers/) first.

## At GitLab

1. **User settings** → **Applications** (or a group's **Settings** → **Applications**, or
   on your own GitLab **Admin** → **Applications** for an instance-wide app) → **Add new
   application**.
2. **Redirect URI**: `{public_url}/auth/callback/gitlab`, for example
   `https://manthan.your-server.example/auth/callback/gitlab`.
3. **Confidential**: on. **Scopes**: `openid`, `email`, `profile`.
4. **Save application**; copy the **Application ID** (client id) and the **Secret**.

## In Manthan

1. Turn on **Google, GitHub, Microsoft, Apple and GitLab** (`auth.providers.social.enabled`).
2. **Identity providers** → **GitLab** → paste the application id and the secret. For your
   own GitLab, set **GitLab address** (the address you open GitLab at); GitLab.com is the
   default.
3. Groups: GitLab sends the groups the person is a direct member of (`groups_direct`), as
   full paths such as `acme/platform`. Map them in **Extra settings**:

   ```json
   { "group_roles": [{ "group": "acme/platform", "org": "<org slug>", "role": "member" }] }
   ```

Config file:

```toml
[auth.identity_providers.gitlab]
kind = "oidc"
preset = "gitlab"
display_name = "GitLab"
enabled = true
settings = { client_id = "abc123", issuer = "https://gitlab.example.com" }
client_secret_file = "/etc/manthan/gitlab-client-secret"
```

## Test it

**Continue with GitLab** from a private window. On your own GitLab, a certificate the server
does not trust makes the sign-in fail with `unavailable` in the audit entry: give GitLab a
certificate from a public authority, or add your CA to the server's system trust store.
