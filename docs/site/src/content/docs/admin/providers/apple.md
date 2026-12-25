---
title: Apple
description: Set up "Continue with Apple" with a Services ID and a Sign in with Apple key.
sidebar:
  order: 4
---

Lets people sign in with their Apple Account. It needs a paid Apple Developer membership. Read
[Identity providers](../../identity-providers/) first.

## At Apple

In **Certificates, Identifiers & Profiles** of your developer account:

1. **Identifiers** → an **App ID** with **Sign in with Apple** enabled (create one if you have
   none).
2. **Identifiers** → **+** → **Services IDs**. Its identifier (for example
   `com.example.manthan.signin`) is the **client id**. Enable **Sign in with Apple** →
   **Configure**: pick the App ID, add your server's host name under **Domains and
   Subdomains** (no scheme), and add `{public_url}/auth/callback/apple` under **Return URLs**,
   for example `https://manthan.your-server.example/auth/callback/apple`.
3. **Keys** → **+** → enable **Sign in with Apple**, configure it with the App ID, register,
   and **download the .p8 file** (it can be downloaded only once). Note the **Key ID**.
4. Your **Team ID** is shown at the top right of the developer account.

Apple sends people back with a form post, which the callback accepts. It needs HTTPS; Apple
does not accept `localhost`.

## In Manthan

1. Turn on **Google, GitHub, Microsoft, Apple and GitLab** (`auth.providers.social.enabled`).
2. **Identity providers** → **Apple** → paste the Services ID as **Client ID**, the **Team
   ID**, the **Key ID**, and the whole content of the .p8 file as **Private key**.

Config file:

```toml
[auth.identity_providers.apple]
kind = "oidc"
preset = "apple"
display_name = "Apple"
enabled = true
settings = { client_id = "com.example.manthan.signin", team_id = "ABCDE12345", key_id = "XYZ987WVU6" }
client_secret_file = "/etc/manthan/apple-signin.p8"
```

Manthan makes the short-lived client secret Apple wants from the key itself, so nothing
expires on your side. People may choose **Hide My Email**: their account then has an
`@privaterelay.appleid.com` address, which only reaches them if your mail is sent from a domain
registered under **Sign in with Apple for Email Communication**. Apple sends the name only the
first time someone signs in.

## Test it

On an Apple device or in any browser: **Continue with Apple**, confirm, and you are back on
the console.
