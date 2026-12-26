---
title: Identity providers
description: Sign in with Google, GitHub, Microsoft, Apple, GitLab, any OpenID Connect provider or an LDAP directory; accounts made on first sign-in, linking by verified email, and groups to organisation roles.
sidebar:
  order: 14
---

An identity provider lets people sign in with an account they already have elsewhere. Manthan
speaks OpenID Connect (Google, Microsoft, Apple, GitLab, Microsoft Entra ID, Keycloak, Zitadel,
Authentik and any other OpenID Connect provider), GitHub's OAuth, and LDAP (OpenLDAP, Active
Directory, FreeIPA and others). SAML is [not available yet](../providers/saml/).

## Set-up guides

| Provider | Guide |
|---|---|
| Google | [Google](../providers/google/) |
| GitHub and GitHub Enterprise | [GitHub](../providers/github/) |
| Microsoft personal and work accounts, Entra ID | [Microsoft](../providers/microsoft/) |
| Apple | [Apple](../providers/apple/) |
| GitLab.com and your own GitLab | [GitLab](../providers/gitlab/) |
| Keycloak, Zitadel, Authentik, any OpenID Connect | [OpenID Connect](../providers/oidc/) |
| LDAP and Active Directory | [LDAP and Active Directory](../providers/ldap/) |

## Before you start

- **A sealing key.** Client secrets and bind passwords added in the console are stored
  encrypted with `secrets.sealing_key`. See [Two-step sign-in › Turn it
  on](../two-step-sign-in/#turn-it-on) for how to make one. Without it the console refuses to
  store a secret, and provider sign-in cannot start.
- **The right public address.** The address the provider sends people back to is
  `{public_url}/auth/callback/{slug}`, for example
  `https://manthan.your-server.example/auth/callback/google`. It must match exactly what you
  register at the provider, so set `public_url` first. Changing it later means updating the
  redirect URL at every provider.
- **The flag of the kind.** Google, GitHub, Microsoft, Apple and GitLab need
  `auth.providers.social.enabled`; Entra ID, Keycloak, Zitadel, Authentik and other OpenID
  Connect providers need `auth.providers.oidc.enabled`; directories need
  `auth.providers.ldap.enabled`. All are off by default.

## Add a provider in the console

**Settings** → **Sign-in methods** → **Identity providers** → pick the kind → **Add
provider**. The form shows the redirect URL to copy, asks for what the kind needs (client id,
tenant, issuer…), and takes the secret once. **Extra settings (JSON)** holds the rest, for
example:

```json
{
  "allowed_email_domains": ["example.com"],
  "trust_email": false,
  "scopes": "openid email profile",
  "claims": { "email": "email", "name": "name", "groups": "groups" },
  "group_roles": [{ "group": "manthan-admins", "org": "<org slug>", "role": "admin" }]
}
```

The server tries the settings before saving them (`400 invalid_body` names what is wrong).
Secrets are never shown again; **Edit** can replace or remove them. A provider that is on
appears as a button on the sign-in page.

## Or in the config file

```toml
[auth.identity_providers.google]
kind = "oidc"
preset = "google"
display_name = "Google"
enabled = true
jit_provisioning = false
settings = { client_id = "1234-abc.apps.googleusercontent.com" }
client_secret_file = "/etc/manthan/google-client-secret"
```

The secret comes only from `client_secret_file` (or `bind_password_file` for a directory), or
from `MANTHAN_AUTH__IDENTITY_PROVIDERS__<SLUG>__CLIENT_SECRET` (for slugs without dashes).
Providers from the config file show **Config file** in the console: there you can only turn
them on or off; everything else changes in the file and needs a restart. A slug is lowercase
letters, digits and dashes.

## Who may sign in

**Existing accounts.** Someone who signed in with the provider before is recognised by the
provider's own id for them. Someone new to the provider but with an account here is linked to
that account only when **Link to an existing account with the same verified email**
(`auth.account_linking.by_verified_email`) is on and both sides have the address verified (the
provider says `email_verified`, or the provider has `"trust_email": true`; GitHub uses the
primary verified address). Otherwise the sign-in is refused, so a provider account with
someone else's address cannot take over theirs.

:::caution[trust_email and linking by verified email]
With `auth.account_linking.by_verified_email` on, a provider with `"trust_email": true` is
taken at its word for every address it sends. If people can type any address at that
provider (a self-service Keycloak realm, a directory where users edit their own `mail`), one
of them can set someone else's address and sign in to that person's account here. Turn
`trust_email` on only for a provider that itself controls every address, such as your
company's directory. Directories (LDAP) have `trust_email` on by default: set
`"trust_email": false` if your directory lets people change their address. The console warns
on the identity-provider list and in the editor while both are on.
:::

**New accounts.** A new account is made on first sign-in only when both **Make accounts on
first sign-in** (`auth.sso.jit_provisioning`) and the provider's own **Make an account on
first sign-in** are on, and sign-up is open (`auth.signup.mode = "open"`). The email domain
lists of sign-up (`auth.signup.email_domains_allow` and `_deny`) and its per-address limit
(`auth.signup.per_ip_limit` per `auth.signup.per_ip_window`) apply, and the new account
gets the `plans.open_signup` plan. `allowed_email_domains` on the provider narrows it further.

People see their linked sign-ins on **Your account** and can unlink them, except the last way
they have to sign in.

## Groups to organisation roles

`group_roles` maps the groups the provider sends to roles in [organisations](../organisations/), named by their slug:

```json
"group_roles": [
  { "group": "engineering", "org": "acme", "role": "member" },
  { "group": "eng-leads", "org": "acme", "role": "admin" }
]
```

At every sign-in, for each organisation named in the rules, the person is added with the
highest matching role, changed, or removed when no group matches any more. Memberships that an
admin added by hand are never touched, and organisations no rule names are left alone. Groups
come from the `groups` claim (`groups_direct` on GitLab; set `claims.groups` for another one),
and from `memberOf` in a directory, where both the full DN and its first `cn` work as the
group name.

## When something goes wrong

The sign-in page shows a short message and the audit log (**Settings** → **Audit**) has an
`auth.login.failure` entry with the reason. Common causes:

| Message or reason | Fix |
|---|---|
| "That sign-in took too long or was already used" | The person took more than ten minutes at the provider, or used the back button. They start again. |
| `redirect_uri_mismatch` at the provider | The redirect URL registered at the provider differs from `{public_url}/auth/callback/{slug}`. |
| "This account cannot sign in here" | No account is linked and none may be made: accounts on first sign-in are off, sign-up is not open, or an account with the address exists but linking is off or an address is not verified. |
| `misconfigured` in the audit entry | A setting or the secret is wrong; the entry's provider and the server log say which. |
