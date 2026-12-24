---
title: Reference
description: The generated references for feature flags, manthan.toml settings and the HTTP API.
sidebar:
  label: Overview
  order: 0
---

The references in this section are **generated, not written by hand**, so they always match the
code of this release. A test fails when a flag, a setting or an endpoint changes without them.

- **[Feature flags](flags/)**: every flag with its type, default, allowed values, targeting
  scopes and whether it needs a restart, generated from the flag catalogue. How to change them:
  [Feature flags](../admin/feature-flags/).
- **[Settings](settings/)**: every `manthan.toml` key with its type, default and environment
  variable, generated from the config schema. How the layers combine:
  [Configuration](../getting-started/configuration/).
- **[HTTP API](api/)**: every endpoint with its authentication and its request and response
  bodies, generated from the server's OpenAPI 3.1 document.

On a running server the same information is in `manthan-server config show`,
`manthan-server flags list` and `GET /openapi.json` (sign-in needed unless the flag
[`api.openapi.public`](flags/#api.openapi.public) is on).
