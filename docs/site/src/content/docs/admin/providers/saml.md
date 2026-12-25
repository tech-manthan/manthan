---
title: SAML
description: Why SAML sign-in is not available yet, and what to use instead.
sidebar:
  order: 8
---

SAML is not available yet. `GET /auth/saml/{provider}/metadata` answers `403
feature_disabled` while `auth.providers.saml.enabled` is off and `501 not_implemented` when
it is on, and the console refuses to add a SAML provider.

**Why:** a safe SAML implementation needs an XML signature library. The Rust options either
link OpenSSL or the `xmlsec` C library, which this project's dependency policy does not allow,
or have not had the review that signature checking needs (SAML signature wrapping attacks are
a common source of account takeovers). SAML waits until a library passes that bar.

**Instead:** nearly every SAML identity provider also speaks OpenID Connect. Okta, Microsoft
Entra ID, Google Workspace, Keycloak, Ping, OneLogin, JumpCloud and Authentik all do. Use the
[OpenID Connect guide](../oidc/) (or [Microsoft and Entra ID](../microsoft/)), and SCIM for
provisioning accounts ahead of sign-in.
