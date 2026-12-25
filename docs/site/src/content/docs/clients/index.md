---
title: Client libraries
description: Manthan's own client libraries for Python, TypeScript and Rust.
sidebar:
  order: 1
---

Manthan has its own client libraries for **Python**, **TypeScript / JavaScript** and **Rust**.
Chat, completions, embeddings and models use the same call shapes as the OpenAI libraries, so
code moves over with few changes. The libraries also cover what only Manthan has: API keys, your
account with its plan and usage, invites, feature flags, sign-in, and the admin API (people,
invites, waitlist, models, aliases, plans, flags, usage, audit and the model catalog).

| | Python | TypeScript | Rust |
|---|---|---|---|
| Package | `manthan-client` (import `manthan`) | `manthan-client` | `manthan-client` (crate `manthan_client`) |
| Needs | Python 3.10+ | Node 22.18+, Deno, Bun or a browser | Rust stable, Tokio |
| Runtime dependencies | none (standard library) | none (`fetch`) | `reqwest`, `serde`, `tokio` |
| Guide | [Python](./python/) | [TypeScript](./typescript/) | [Rust](./rust/) |

The packages are not on PyPI, npm or crates.io yet: install them from a copy of the Manthan
source, as each guide shows.

## What every library does

- **Base URL and key** come from arguments, or from the environment variables
  `MANTHANSDK_BASE_URL` (your server's address, its `public_url`) and `MANTHANSDK_API_KEY`
  (`mk_live_…`). A trailing `/v1` on the base URL is fine. (They are not `MANTHAN_*` because the
  server reads every `MANTHAN_*` variable as its own setting and refuses unknown ones.)
- **Streaming** of chat and text completions over server-sent events; keep-alive and queue
  comments are skipped, and an error inside the stream raises a typed error.
- **Retries** with exponential backoff (0.5 s, 1 s, 2 s … up to 8 s, with jitter) on 429, on 5xx
  except 501, and on connection errors; `Retry-After` is honoured (up to 60 s). Two retries by
  default (`max_retries`).
- **Typed errors** chosen by HTTP status, like the OpenAI libraries (`NotFoundError`,
  `RateLimitError`, …), each carrying the server's stable `code` (such as `model_not_found`),
  `param` and the `x-request-id`. `feature_disabled` gets its own `FeatureDisabledError` with the
  flag's name; 501 `not_implemented` is `NotAvailableYetError`. Every code is listed in
  [Troubleshooting](../troubleshooting/#clients-get-errors) and in the libraries' `ERROR_CODES`.
- **Timeouts**: per request, and for streams per wait for the next bytes (default 600 s).
- **Sign-in** for scripts that need a session (managing API keys, the admin API): `auth.login`
  with email and password; the access token is refreshed once when it expires.
- **No telemetry.** The libraries send only the requests you make.

## Keys and sessions

Model calls (chat, completions, embeddings, models, `me`, flags) work with an **API key**.
Managing API keys and invites, and the whole admin API, refuse API keys by design: sign in with
`auth.login` first (an admin account for `/admin`).

## Every route, and the ones not available yet

Besides the named methods, each library can call **any** operation of the
[HTTP API](../reference/api/) by its operation id (`call("get_v1_orgs")`), using a table
generated from the server's OpenAPI description. Each entry says whether the route is
`available`. Routes of features that are still being built are in the table but marked
`available: false`: the server answers them with 403 `feature_disabled` while their flag is off,
and 501 `not_implemented` after. **Not available yet:**

- Two-factor sign-in, passkeys, email sign-in links and codes, single sign-on (OIDC, SAML, LDAP)
  and linked identities; identity providers in the admin API.
- Organisations, teams, members, org usage and SCIM provisioning.
- Web chat: conversations, projects, memory, chat settings and share links.
- Files, rerank, audio transcription, the Responses API and the Anthropic-style Messages API.
- Workers and cluster status, abuse reports, the public status page.

The tables follow the server: when one of these features is built, the libraries are regenerated
and its routes become available.

## How the libraries are made

The server's OpenAPI description is kept in the source as a snapshot
(`sdk/clients/openapi.json`), together with the error-code table and the list of routes that are
not built yet. The Python and TypeScript types and the operation tables of all three libraries are
generated from it; the resource methods on top are written by hand. The Rust crate uses the
server's own wire types. A test fails when the snapshot differs from what the server generates,
or when generated code is stale (`just clients-gen` rewrites both).
