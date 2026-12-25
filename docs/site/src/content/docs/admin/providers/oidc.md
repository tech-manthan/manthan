---
title: OpenID Connect (Keycloak and others)
description: Company single sign-on with any OpenID Connect provider, with Keycloak as the worked example and notes for Zitadel and Authentik.
sidebar:
  order: 6
---

Any provider that publishes `/.well-known/openid-configuration` works: Keycloak, Zitadel,
Authentik, Okta, Auth0, Dex, Ping, OneLogin and others. Read
[Identity providers](../../identity-providers/) first.

What Manthan needs from the provider: a **confidential client** using the authorisation code
flow (PKCE is always sent), the redirect URI `{public_url}/auth/callback/{slug}`, the scopes
`openid email profile`, and an ID token signed with RS256, ES256 or EdDSA.

## Keycloak

1. In your realm: **Clients** → **Create client**. **Client type** OpenID Connect,
   **Client ID** `manthan`.
2. **Capability config**: **Client authentication** on, **Standard flow** on; everything
   else off.
3. **Login settings**: **Valid redirect URIs** `{public_url}/auth/callback/keycloak`, for
   example `https://manthan.your-server.example/auth/callback/keycloak`; **Web origins** your
   `public_url`.
4. **Credentials** tab: copy the **Client secret**.
5. Groups (optional): **Client scopes** → `manthan-dedicated` → **Add mapper** → **By
   configuration** → **Group Membership**, token claim name `groups`, **Full group path**
   off (or match the full paths such as `/engineering` in `group_roles`), **Add to ID token**
   on.
6. The issuer is `https://<keycloak host>/realms/<realm>`.

In Manthan:

1. Turn on **Company single sign-on (OpenID Connect)** (`auth.providers.oidc.enabled`).
2. **Identity providers** → **Keycloak** → **Issuer URL** (above), **Client ID** `manthan`,
   the client secret.
3. Keycloak's addresses are only marked verified when **Email verified** is set on the user;
   if your realm manages addresses itself, add `"trust_email": true` in **Extra settings**.

Config file:

```toml
[auth.identity_providers.keycloak]
kind = "oidc"
preset = "keycloak"
display_name = "Company sign-in"
enabled = true
jit_provisioning = true
client_secret_file = "/etc/manthan/keycloak-client-secret"

[auth.identity_providers.keycloak.settings]
issuer = "https://sso.example.com/realms/staff"
client_id = "manthan"
group_roles = [{ group = "engineering", org = "org_01…", role = "member" }]
```

## Zitadel

**Projects** → your project → **New application** → **Web**, authentication method **Code**
(client secret), redirect URI as above. The issuer is your instance's address. To send roles
as groups, set `"claims": {"groups": "urn:zitadel:iam:org:project:roles"}`; Zitadel sends
that claim as an object, so the project role keys become the group names only when your
Zitadel action flattens it into a list. Turn on **User Info inside ID Token** so the email
arrives in the token.

## Authentik

**Applications** → **Providers** → **Create** → **OAuth2/OpenID Provider**, client type
**Confidential**, redirect URI as above, signing key set. The issuer is
`https://<authentik host>/application/o/<application slug>/`. Groups arrive in `groups` with
the default scope mappings.

## Other providers

Pick **Any OpenID Connect provider**, enter the issuer (Manthan reads its discovery
document), the client id and secret. If the provider names claims differently, set
`"claims": {"email": "…", "name": "…", "groups": "…"}`. Extra scopes go in `"scopes"`, which
must contain `openid`.

## Test it

From a private window, **Continue with {name}**. With accounts on first sign-in on, a new
directory user lands on the console with a new account; with `group_roles`, **Organisations**
shows the membership. A wrong issuer or client id is refused when you save the provider.
