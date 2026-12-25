# ADR-0015: Dependency licences: permissive only, enforced by cargo-deny

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §12; CLAUDE.md)

## Context

Manthan's **own licence is undecided**: personal use now, open source or commercial later
(ARCHITECTURE-PLAN §12). To keep both paths open, no dependency may force a licence on Manthan or
restrict commercial use. This ADR is about **what we depend on**, not about Manthan's licence.

## Decision

- Allowed SPDX licences for Rust crates (the `deny.toml` allow-list):
  `MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`,
  `Zlib`, `MPL-2.0`, `Unicode-3.0`, `CDLA-Permissive-2.0`, `0BSD`.
  - `Apache-2.0 WITH LLVM-exception` only relaxes Apache-2.0.
  - `Unicode-3.0` is a permissive data licence used by common crates (`unicode-ident`, ICU4X).
  - `CDLA-Permissive-2.0` (added 2026-12-19, Phase 1.0, approved with Phase 0): permissive data
    licence of `webpki-roots`, the Mozilla CA list used by `sqlx`'s TLS.
  - `0BSD` (added 2026-12-19, approved by the project owner): BSD without the attribution duty.
    Used by `quoted_printable`, which `lettre` (the SMTP mailer) needs.
  - `MPL-2.0` is file-level copyleft: allowed as an unmodified dependency; if we patch an MPL file,
    that file's changes are published under MPL.
- **Not allowed:** GPL, LGPL, AGPL, SSPL, BUSL/BSL, Elastic, "Commons Clause", non-commercial or
  unlicensed code. Dual-licensed crates are fine if one allowed option exists.
- **Enforcement:** `cargo deny check` (licences, advisories, bans, sources) runs in `just check`
  and CI; a failure blocks merging. Unknown registries and git sources are denied.
- **Exceptions** (a single crate with another licence) require an ADR update and the user's
  approval, then a scoped `[[licenses.exceptions]]` entry in `deny.toml` with a comment linking it.
- Our own crates are `publish = false` with `license = "FSL-1.1-ALv2"` (the user's decision of
  2026-12-25, text in `LICENSE.md`); `deny.toml` ignores private crates.
- The same policy applies outside Cargo:
  - **npm** packages in `web/admin` (and later the VS Code extension): checked with a licence
    checker in CI (to be added).
  - **Runtime tools** we ship or require (llama.cpp `llama-server`: MIT; Tailscale client:
    BSD-3-Clause; cloudflared: Apache-2.0).
  - **Model weights** used for tests and defaults: permissive licences (Apache-2.0/MIT or similar)
    as recorded in `docs/specs/test-models.md`; models with use restrictions may be configured by
    an operator but are never bundled or made default.
  - Vendored or copied code (e.g. snippets from other projects) must carry its licence header.

## Consequences

- Manthan can later be released under any licence, including closed source.
- Some useful crates are off-limits (e.g. GPL-only); we pick alternatives or write our own.
- A third-party licence notice file must be generated for releases (e.g. `cargo about`), planned
  with signed releases.

## Alternatives considered

- **Allow LGPL for dynamically linked libraries:** Rust links statically by default; too easy to
  get wrong.
- **Allow copyleft and decide Manthan's licence now (e.g. GPL):** the user has not decided.
- **Manual review without tooling:** does not scale; transitive dependencies change on every
  `cargo update`.
