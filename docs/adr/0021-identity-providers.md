# ADR-0021: One identity-provider trait for OIDC, social OAuth, SAML and LDAP; Manthan stays the session issuer

- **Status:** Proposed (contract step; accepted when the coordinator merges it and the user approves)
- **Date:** 2026-12-25
- **Deciders:** project owner (Phase 3 plan), contract step
- **Contract:** [server-v1.md](../specs/server-v1.md) § Sign-in methods

## Context

Phase 3 adds TOTP, passkeys, magic links, email codes, social sign-in (Google, GitHub, Microsoft,
Apple, GitLab), any OIDC provider (Keycloak, Zitadel, Authentik, Entra), SAML 2.0 and LDAP/AD, with
just-in-time accounts, account linking and group → role mapping. Each must be switchable by flag,
testable without real third-party traffic, and safe with the domain coming from config
(`public_url`), which may change.

## Decision

- **Manthan keeps issuing its own sessions.** Every method ends in the Phase 1 session (EdDSA access
  JWT and rotating refresh token, ADR-0007). External providers only prove who someone is; their
  tokens are never stored or passed on.
- **One trait for every external protocol:** `manthan_auth::identity::IdentityProvider` with
  `start` / `finish` for redirect protocols (OIDC, OAuth, SAML) and `authenticate_password` for
  LDAP, all returning one `ExternalIdentity { subject, email, email_verified, display_name,
  groups }`. Account linking, just-in-time accounts and group mapping are written once, above the
  trait. Social providers are OIDC or OAuth presets, not separate code paths.
- **Providers are rows** (`identity_providers`), from config (read-only, secrets in config) or from
  the admin UI (secrets sealed in the database). Each has its own `enabled`, and each method kind
  also has a global flag.
- **Identities link by `(provider, subject)`.** Email is used to link only when the provider and the
  account both have it verified and `auth.account_linking.by_verified_email` is on.
- **All flow state is one challenge table** (`auth_challenges`): single use, expiring, attempt
  counted, secrets hashed or sealed. No server memory between steps, so it works across replicas.
- **Secrets that must be read back are sealed** with a key from config (`SecretSealer`), bound to
  their row by a context string. Secrets that only need checking are SHA-256 hashes, as in Phase 1.
- **Second step is a state of sign-in, not a separate login.** Any method may answer 202
  `mfa_required`; TOTP, recovery codes or a passkey finish it.
- **Passkeys are bound to the host of `public_url`** (relying-party id), never to the request's
  `Host`. A domain change makes people register again; that is documented and reported by
  `doctor`.
- **Tests never call real providers.** `FakeIdentityProvider` covers the account logic; protocol
  implementations are tested against local fakes (a local OIDC issuer, a SAML IdP built from test
  keys, an in-process LDAP stub).

## Consequences

- Adding a provider is a preset and a settings form, not new account logic.
- SAML and LDAP need protocol crates with permissive licences; their choice is a change request
  (requests.md). If none passes review, that method waits.
- Without a sealing key, admin-entered providers and TOTP stay off; the server still runs.
- A compromised provider can sign in only the accounts linked to it, and only make memberships in
  the orgs its group mapping names (an org's own SSO only in that org).

## Alternatives considered

- **Delegate all sign-in to an external IdP (Keycloak, Zitadel) and only accept its tokens:** one
  protocol in Manthan, but every install would need a second service, and the free personal setup
  would get heavier. Rejected; those products remain supported as providers.
- **A separate code path per provider:** quicker for the first one, but the linking and role rules
  would be repeated and drift. Rejected.
- **Storing provider tokens to call provider APIs later:** not needed, and a liability. Rejected.
- **Encrypting the whole database instead of sealing columns:** not portable across SQLite and
  Postgres, and does not protect against a running-server leak. Rejected.
