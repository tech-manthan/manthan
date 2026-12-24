---
title: Reference
description: Where the generated API reference and settings and flags reference live.
---

The references in this section are **generated, not written by hand**, so they always match the
code:

- **HTTP API reference**: generated from the server's OpenAPI 3.1 document. A running server
  serves it at `GET /openapi.json` (sign-in needed unless the flag `api.openapi.public` is on).
- **Settings reference**: every `manthan.toml` key with its type, default and environment
  variable, generated from the config schema.
- **Feature flags reference**: every flag with its type, default, allowed values, targeting
  scopes and whether it needs a restart, generated from the flag catalogue.

:::note[Coming in a later release]
The generated pages are not built yet. Until they are, the same information is in the source
repository: `docs/specs/api.md`, `docs/specs/config.md` and `docs/specs/flags.md`, and on a
running server in `manthan-server config show`, `manthan-server flags list` and
`/openapi.json`.
:::
