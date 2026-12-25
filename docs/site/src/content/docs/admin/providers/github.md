---
title: GitHub
description: Set up "Continue with GitHub" with a GitHub OAuth app, optionally limited to members of your GitHub organisations, and GitHub Enterprise Server.
sidebar:
  order: 2
---

Lets people sign in with their GitHub account. Read
[Identity providers](../../identity-providers/) first.

## At GitHub

1. **Settings** → **Developer settings** → **OAuth Apps** → **New OAuth App** (for an
   organisation: the organisation's **Settings** → **Developer settings** → **OAuth Apps**).
   Use an OAuth app, not a GitHub App.
2. **Homepage URL**: your `public_url`.
3. **Authorization callback URL**: `{public_url}/auth/callback/github`, for example
   `https://manthan.your-server.example/auth/callback/github`.
4. **Register application**, then **Generate a new client secret**. Copy the **Client ID**
   and the secret.

## In Manthan

1. Turn on **Google, GitHub, Microsoft, Apple and GitLab** (`auth.providers.social.enabled`).
2. **Identity providers** → **GitHub** → **Add provider**; paste the client id and secret.
3. Optional **Extra settings**:
   - `{"allowed_orgs": ["your-org"]}`: only members of these GitHub organisations may sign in.
     Manthan then asks for the `read:org` scope, and the organisation may need to approve the
     app (**Third-party access**).
   - `{"allowed_email_domains": ["example.com"]}`.
4. GitHub Enterprise Server: set **GitHub Enterprise address** to the address you open
   GitHub at, and in **Extra settings** `"api_url"` to its API address, usually
   `{address}/api/v3`.

Config file:

```toml
[auth.identity_providers.github]
kind = "oauth"
preset = "github"
display_name = "GitHub"
enabled = true
settings = { client_id = "Iv1.abc123", allowed_orgs = ["your-org"] }
client_secret_file = "/etc/manthan/github-client-secret"
```

Manthan uses the account's **primary, verified** email address; an account without one cannot
sign in. With `allowed_orgs` or `group_roles` set, the person's GitHub organisations (their login
names) are the groups that `group_roles` matches.

## Test it

**Continue with GitHub** on the sign-in page, authorise the app, and you are back on the
console. A member of no allowed organisation gets "This account cannot sign in here".
