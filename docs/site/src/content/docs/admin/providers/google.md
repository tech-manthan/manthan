---
title: Google
description: Set up "Continue with Google" with a Google Cloud OAuth client.
sidebar:
  order: 1
---

Lets people sign in with a Google account or a Google Workspace account. Read
[Identity providers](../../identity-providers/) first for the sealing key, accounts made on
first sign-in and linking.

## At Google

1. Open the Google Cloud console, pick or create a project, and go to **APIs & Services** →
   **OAuth consent screen** (on newer consoles: **Google Auth Platform** → **Branding**).
   Fill in the app name and support email. For a Workspace-only server, choose **Internal**
   as the audience; otherwise **External**, and publish the app when you are done testing.
2. **Data access** (or **Scopes**): add `openid`, `email` and `profile`. No sensitive scopes
   are needed.
3. **Clients** (or **Credentials** → **Create credentials** → **OAuth client ID**):
   application type **Web application**.
4. **Authorised redirect URIs**: add `{public_url}/auth/callback/google`, for example
   `https://manthan.your-server.example/auth/callback/google`. Use the slug you will give the
   provider in Manthan; `google` is the default.
5. Create, and copy the **Client ID** and **Client secret**.

## In Manthan

In **Settings** → **Sign-in methods**:

1. Turn on **Google, GitHub, Microsoft, Apple and GitLab** (`auth.providers.social.enabled`).
2. **Identity providers** → **Google** → **Add provider**. Paste the client id and the client
   secret, and save.
3. Optional: in **Extra settings**, `{"allowed_email_domains": ["example.com"]}` keeps out
   addresses from other domains (Google sends `hd` too, but the address is what Manthan
   checks).

Or in the config file:

```toml
[auth.identity_providers.google]
kind = "oidc"
preset = "google"
display_name = "Google"
enabled = true
settings = { client_id = "1234-abc.apps.googleusercontent.com" }
client_secret_file = "/etc/manthan/google-client-secret"
```

Google marks its addresses as verified, so linking by verified email works when
`auth.account_linking.by_verified_email` is on.

## Test it

Open the sign-in page in a private window: **Continue with Google** is there. Sign in with an
account that already exists here (or turn on accounts on first sign-in). You land on the
console; **Your account** → **Linked sign-ins** lists Google. If Google shows
`redirect_uri_mismatch`, the URI in step 4 differs from the one in the provider form.
