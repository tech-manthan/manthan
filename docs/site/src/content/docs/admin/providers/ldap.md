---
title: LDAP and Active Directory
description: Sign in with a directory user name and password (OpenLDAP, Active Directory, FreeIPA), with accounts made on first sign-in and groups to organisation roles.
sidebar:
  order: 7
---

The sign-in page gets a button with the provider's name; it asks for the directory user name
and password, which Manthan checks against your directory. Read
[Identity providers](../../identity-providers/) first.

## How it signs in

1. Binds with the service account (or anonymously when none is set).
2. Searches `search_base` with `user_filter`, where `{username}` is replaced by what the person
   typed (escaped). Exactly one entry must match.
3. Binds as that entry with the typed password. An empty password is always refused.
4. Reads the email, name and groups from the entry. The account is matched by the entry's
   stable id (`entryUUID`, `objectGUID`, or `id_attribute`), not by user name.

The connection is always encrypted: `ldaps://`, or `ldap://` with StartTLS. Plain `ldap://`
without encryption is allowed only to the same machine. Ten failed tries for one user name or
from one client address within 15 minutes are refused for the rest of the window.

## Settings

| Setting | Default | Meaning |
|---|---|---|
| `url` | (required) | `ldaps://dc1.example.com:636` or `ldap://dc1.example.com:389` |
| `starttls` | `true` | For `ldap://` URLs. |
| `bind_dn` | empty (anonymous) | The service account, for example `cn=manthan,ou=services,dc=example,dc=com`. |
| `search_base` | (required) | Where people are, for example `ou=people,dc=example,dc=com`. |
| `user_filter` | `(&(objectClass=person)(uid={username}))` | Active Directory: `(&(objectClass=user)(sAMAccountName={username}))`. |
| `email_attribute` | `mail` | |
| `name_attribute` | `displayName` | |
| `group_attribute` | `memberOf` | Group DNs; both the full DN and its first `cn` match `group_roles`. |
| `id_attribute` | `entryUUID` or `objectGUID` | A stable id attribute. |
| `trust_email` | `true` | Directory addresses count as verified. |
| `tls_ca_pem` | system roots | Your own CA certificate in PEM, for a directory with a private certificate. |

The service account password is the provider's secret: in the console form, or
`bind_password_file` in the config file.

## In Manthan

1. Turn on **LDAP and Active Directory** (`auth.providers.ldap.enabled`).
2. **Identity providers** → **LDAP or Active Directory** → fill in the settings above.

Active Directory example in the config file:

```toml
[auth.identity_providers.corp]
kind = "ldap"
display_name = "Corp account"
enabled = true
jit_provisioning = true
bind_password_file = "/etc/manthan/ldap-bind-password"

[auth.identity_providers.corp.settings]
url = "ldaps://dc1.corp.example.com:636"
bind_dn = "CN=manthan,OU=Service Accounts,DC=corp,DC=example,DC=com"
search_base = "OU=Staff,DC=corp,DC=example,DC=com"
user_filter = "(&(objectClass=user)(sAMAccountName={username}))"
group_roles = [{ group = "Manthan Admins", org = "org_01…", role = "admin" }]
```

Give the service account read access to the search base only. On Active Directory, LDAPS
needs a domain controller certificate; add your enterprise CA as `tls_ca_pem` if it is not in
the system trust store.

## Test it

Click the provider's button on the sign-in page and sign in with a directory account. With
accounts on first sign-in on, a new user gets an account; the audit log shows
`auth.login.success` with method `ldap`. `invalid_credentials` in a failure entry means the
user was not found or the password was wrong; `unavailable` means the server could not reach or
trust the directory.
