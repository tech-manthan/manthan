# Phase 0 red-team results

Red-team pass requested by the user on 2026-12-19, after Phase 0 approval. Five attacker agents ran on this Mac, all locally: R1 protocol types, R2 database, R3 tooling/supply chain/CI, R4 design (auth/flags/quotas), R5 live llama-server sidecar. Fixes land on branch `fix/p0-redteam`; the Phase 1 coordinator merges it.

Status per finding: **Open**, **Fixed** (commit) or **Accepted** (reason).

## R4: design review (read-only)

| ID | Sev | Finding | Fix to apply (spec) | Status |
|---|---|---|---|---|
| R4-1 | High | A stolen JWT or refresh cookie mints a 365-day API key that survives password reset | api.md: `POST /v1/me/api-keys` needs `current_password` or `auth_time` ≤ 5 min (ADR-0007 `auth_time` claim). Password reset revokes all API keys; password change offers it, on by default. Device sessions cannot create keys or invites. Email on key creation. Add T-SESS-06 | Fixed (1813f76, 926bf2d) |
| R4-2 | High | Device-flow phishing gives the attacker a full admin session | Device sessions get 403 `device_session_not_allowed` on `/admin/*` (flag `auth.device_flow.allow_admin`, default false). No `verification_uri_complete` pre-fill for admins. Warning on the approve page. T-DEV-01 raised to High | Fixed (1813f76, 926bf2d) |
| R4-3 | High | A leaked admin invite gives instant, unverified admin; a second admin survives the reset | `role=admin` invites must be email-locked with `max_uses=1`. Unverified users get 403 `email_not_verified` on `/admin/*` and `/v1/me/invites`. Audit alert when an admin user is created. T-SIGN-05 raised | Fixed (1813f76, CHECK in 29d3534) |
| R4-4 | Med-High | IPv6 address rotation defeats per-IP limits, allowing distributed password guessing | Per-IP buckets keyed on IPv4 /32 and IPv6 /64. New flag `auth.login.max_failures_per_account_global`; past it, require CAPTCHA (no lockout). Breached-password check moved earlier | Fixed (1813f76, 926bf2d) |
| R4-5 | Med | Another macOS user on loopback counts as a trusted proxy and can spoof X-Forwarded-For | With a tunnel provider, listen on a 0600 Unix socket, or require a proxy shared-secret header (`server.proxy_secret_file`). Add T-LOCAL-03 | Fixed (1813f76) |
| R4-6 | Med | A lost refresh response revokes the whole token family | Idempotent replay for 10 s: the same old token from the same client returns the same successor if it is unused. Revoke only if the successor was used | Fixed (1813f76) |
| R4-7 | Low | `account_disabled` confirms the password was correct | Return `invalid_credentials`; record "disabled" only in the audit log | Fixed (1813f76) |
| R4-8 | Low | CSRF cookie lacks the `__Host-` prefix | Rename to `__Host-manthan_csrf` | Fixed (1813f76) |

Not covered by R4: concurrent reservation of daily tokens, SSE header injection, SPA XSS sinks.

## R1: protocol crate (reproduced; PoC in scratchpad `redteam/r1-protocol/`)

| ID | Sev | Finding | Fix to apply | Status |
|---|---|---|---|---|
| R1-1 | High | Parsing amplifies memory 60×+: untagged/tagged/flatten serde buffers values (`chat.rs:100,177,188`, `common.rs:102`). A 2 MiB body peaked at 136 MiB RSS; 64 MiB bodies reached 3.3 GB and 7.2 s | Cap `limits.max_request_bytes` at about 8 MiB. Count limits enforced while parsing (messages, parts, token batches, extra keys ≤ 64). `ContentPart` gets a visitor that reads `type` first. Parse concurrency bounded by a semaphore | Fixed (926bf2d, 1813f76) |
| R1-2 | High | Every llama.cpp control parameter (`n_predict:-1`, `id_slot`, `lora`, `n_probs`, `ignore_eos`, `samplers`, `grammar`…) survives in `extra` and is re-serialized | Request `extra` is never serialized (`skip_serializing`/private); `backend_params(allow)` is the only way out. These keys are forbidden in `api.extra_params_allowlist`. Nested `extra` in messages and tools is stripped. Add a test | Fixed (926bf2d, 1813f76) |
| R1-3 | Med | SSE injection: `Comment` containing `\n\n` adds an event; `parse_sse` ignores a lone `\r`, so backend bytes pass through unchecked; multi-line `Data` breaks the frame | `to_wire` rejects `\r`/`\n` in comments and emits one `data:` line per line. `parse_sse` handles CR/LF/CRLF. Backend comments are never relayed; frames are rebuilt | Fixed (926bf2d, 1813f76) |
| R1-4 | Low | Big integers are silently turned into floats on re-serialization | Allow-listed parameters validated by type and range before forwarding | Fixed (926bf2d) |
| R1-5 | Low | No range checks (`top_logprobs:255`, `logit_bias` ±1e308 or non-numeric keys, `n`, `best_of`) | A `validate()` on each request → `invalid_body` with `param` | Fixed (926bf2d) |
| R1-6 | Low | Nil and max UUIDs parse as IDs | `FromStr` rejects UUIDs that are not v7 | Fixed (926bf2d) |

## R2: database schema (reproduced on SQLite 3.51 and a throwaway Postgres 16)

| ID | Sev | Finding | Fix to apply | Status |
|---|---|---|---|---|
| R2-1 | High | `usage_events` token/ms columns are `INTEGER` (32-bit on Postgres) but `u32` in Rust: 3e9 → "integer out of range" fails the whole batch | `BIGINT`, or CHECK 0..2^31-1 and clamp; test both engines at `u32::MAX` | Fixed (29d3534) |
| R2-2 | High | Negative token counts accepted, which lowers the daily quota sum | CHECK `>= 0` on every counter and duration | Fixed (29d3534) |
| R2-3 | High | `ON DELETE CASCADE` on `usage_events.user_id` and `invite_redemptions.*`: deleting a user wipes billing and abuse history | `RESTRICT`; erasure becomes an explicit anonymise step | Fixed (29d3534, 1813f76) |
| R2-4 | High | `max_uses` holds only with the exact conditional UPDATE; read-then-write over-redeems | Repository rule + concurrent test on both engines | Fixed (1813f76) |
| R2-5 | Med | A refresh token can have two children; `family_id` not tied to the user | Partial unique index on `sessions(parent_id)`; CHECK pairing `revoked_at` with `revoked_reason` | Fixed (29d3534, 1813f76) |
| R2-6 | Med | SQLite accepts text in BIGINT/bool columns (`expires_at='never'` never expires) | Portable range CHECKs on time columns; `enabled IN (0,1)`; consider STRICT tables | Fixed (29d3534) |
| R2-7 | Med | Email uniqueness relies on normalization; `lower()`/`LIKE` differ between engines | Normalize only in Rust (NFC, trim, lowercase); CHECK trimmed and lowercase; never `lower()`/`LIKE` for identity | Fixed (29d3534, 1813f76) |
| R2-8 | Med | Alias may equal a model name, aliases differ only by case, and an alias can point to a soft-deleted model | `soft_delete` repoints or deletes aliases in one transaction; resolve with `deleted_at IS NULL`; lowercase-only alias rule | Fixed (29d3534, 1813f76) |
| R2-9 | Med | A soft-deleted user's key or token still resolves at the DB level | Every credential lookup joins `users` with `deleted_at IS NULL AND status='active'` | Fixed (1813f76) |
| R2-10 | Low | CHECK gaps: expiry before creation, approved device code with no user, negative interval, unpaired revoked fields, non-hex hashes, empty ids, non-JSON text | Add the listed CHECKs | Fixed (29d3534) |
| R2-11 | Low | Text ordering differs between engines | Paginate by UUIDv7 `id` only; no millisecond arithmetic in SQL | Fixed (1813f76) |

## R3: tooling, supply chain, CI (tested in a clone; no real downloads)

| ID | Sev | Finding | Fix to apply | Status |
|---|---|---|---|---|
| R3-1 | Med | A pre-placed `.part` symlink makes `download-models.sh` append downloaded bytes to any user-writable file (e.g. `~/.zshrc`) before the checksum runs; `mv` into a symlinked directory | Refuse symlinks for `.part` and `dest`; download to a `mktemp` file in the models dir; `mv` that will not follow links; models dir created 0700 and refused if group- or world-writable | Fixed (d8f4a79) |
| R3-2 | Low | curl allows http and redirects to http, so `HF_TOKEN` could travel in cleartext | `--proto '=https' --proto-redir '=https' --tlsv1.2`; reject a non-https `HF_ENDPOINT` | Fixed (d8f4a79) |
| R3-3 | Low | lefthook: a staged directory name can inject cargo flags (`--config` with a `rustc-wrapper`) | Validate crate names `^[a-z0-9_-]+$` and require `crates/<name>/Cargo.toml`; pass `--package=<name>` | Fixed (d8f4a79) |
| R3-4 | Low | `justfile` recipes paste arguments into bash unquoted (`$(…)` runs; spaces split paths) | `set positional-arguments` + `"$@"` | Fixed (d8f4a79) |
| R3-5 | Low | `render_diagrams.py` fetches mermaid-cli unpinned and runs Chrome with `--no-sandbox` | Pin the exact version; drop `--no-sandbox` on macOS | Fixed (d8f4a79) |
| R3-6 | Low | Floating `docker://rhysd/actionlint:1.7.12` tag and `channel = "stable"` toolchain | Pin the docker image by digest; pin `channel = "1.100.1"` | Fixed (d8f4a79) |
| R3-7 | Info | `.gitignore` misses `manthan.toml`/`*.local.toml`, `*.p12`, `id_rsa*`, `.envrc`, `credentials*.json`, `*.db`/`*.sqlite*`, `.claude/settings.local.json` | Add the patterns; gitleaks in pre-commit or CI | Fixed (d8f4a79) |
| R3-8 | Info | cargo-deny has no build-script policy | `[bans.build]` allow-list for build scripts; `executables = "deny"` | Fixed (d8f4a79) |
| R3-9 | Info | The plist template's `sed` substitution is not escaped | Generate the plist with `plutil`/`PlistBuddy` | Fixed (d8f4a79) |

Held up: hard-coded hashes and sizes, name whitelist, quoting, no `pull_request_target`, SHA-pinned actions, read-only permissions, main-only cache saves, no secrets in history.

## R5: live llama-server sidecar (build b11146, tiny model, planned launch contract, 127.0.0.1)

| ID | Sev | Finding | Fix to apply | Status |
|---|---|---|---|---|
| R5-1 | High | `n_predict:-1` + `ignore_eos:true` (or a huge `n_keep`) pins a slot until context fills; with `--parallel 2`, two requests freeze the sidecar for every tenant | Gateway caps `n_predict`/`max_tokens` at a flag-bounded ceiling, forces `ignore_eos:false`, enforces a per-request wall clock (`t_max_predict_ms`), caps `n_keep`; abandoned streams cancel the slot. config.md § Sidecar hardening gets the stripped-parameter list; T-DOS-02 | Fixed (1813f76) |
| R5-2 | Med | `id_slot` is honoured, and out-of-range values silently fall back to another slot: a tenant can pin or evict a chosen slot | Strip `id_slot`/`slot_id` from inbound bodies | Fixed (926bf2d, 1813f76) |
| R5-3 | Med | `n_probs` returns per-token probabilities | Strip `n_probs` (and `logprobs`/`top_logprobs`) unless a flag allows them | Fixed (926bf2d, 1813f76) |
| R5-4 | Med | `/props` (key-protected) leaks the full local model path, build, template and token ids; `/slots` and `/metrics` are internal too | The gateway never proxies `/props`, `/slots`, `/metrics` or the raw `/v1/models`; say so in the spec | Fixed (1813f76) |
| R5-5 | Low | The key is also accepted as `X-Api-Key` and as a bare `Authorization: <key>` | Note in the spec; harmless while the gateway is the only caller | Accepted (harmless while the gateway is the only caller; noted in config.md) |
| R5-6 | Low/Med | On macOS, `ps eww` shows `LLAMA_API_KEY` to the **same** user (other users can't see it) | T-LOCAL-01 and config.md: env hides the key from other users only; same-user isolation needs the dedicated service account (GAP-28) | Accepted (same-user isolation needs the service account, GAP-28; noted in config.md and T-LOCAL-01) |

Held up: only `/health` answers without the key (all 20+ other endpoints return 401); slot save/restore is disabled (501); context overflow returns a clean 400 with no crash; key not on argv; `/slots` shows no prompt text; no usable timing signal on key comparison. Note: the gateway must create sidecar logs with mode 0600.

## Summary of fixes (2026-12-19)

**40 findings: 38 fixed, 2 accepted, 0 open.** The changed contracts are listed per workstream in the "P0 red team" row of [requests.md](../requests.md).

What "Fixed" means depends on the finding:

- **Fixed in code, attack replayed:** R1-1 to R1-6, R3-1 to R3-5 and R3-9, and the schema part of R2-1 to R2-3, R2-5 to R2-8 and R2-10.
- **Fixed in configuration only:** R3-6 to R3-8 (pinned versions, ignore patterns, gitleaks hook, build-script allow-list).
- **Fixed in the contract; Phase 1 still has to build it:** R4-1 to R4-8, R2-4, R2-9, R2-11 and R5-1 to R5-4, plus the parse semaphore of R1-1. Nothing implements these rules yet, so they protect nobody until the named tests in [threat-model.md](../../specs/threat-model.md) exist and pass.

Verification:

| Check | Result |
|---|---|
| `just check` (fmt, clippy, tests, cargo-deny, tooling) | exit 0; `manthan-protocol` 36 tests pass, 13 of them in `tests/redteam_r1.rs` |
| `0001_init.sql` on SQLite 3.51.0 and a throwaway Postgres 16.15 (127.0.0.1, deleted afterwards) | applies to both; 25 of 25 accept/reject cases behave the same on both |
| 20 parallel redemptions of an invite with `max_uses = 3` | exactly 3 granted. Postgres only; the SQLite run belongs to 1.B |
| R1 PoC, 2 MiB body, peak memory | token batch 43 → 11 MiB, content parts 136 → 5 MiB, unknown fields 71 → 6 MiB; an 8 MiB content-parts body is refused in 18 µs |
| R1 PoC, smuggled parameters | re-serialized request holds only `model`, `messages`, `max_tokens`; comment injection returns an error; nil and max ids refused |
| `scripts/test-tooling.sh` | passes; the same checks fail against the scripts of `3e059fc` |
| `actionlint` | exit 0 |

Notes:

- The R1 regression tests use new APIs, so they could not run against the old code. The PoC is the before/after evidence.
- `STRICT` tables (R2-6) were not used, because Postgres does not accept the keyword; range CHECKs do the same work.
- 1.I must confirm that `tailscaled` and `cloudflared` can forward to a Unix socket (R4-5). If not, the proxy secret is the fallback.
- The `[bans.build]` list in `deny.toml` covers the Phase 1.0 dependency tree. All 24 added build scripts were read: none uses the network or reads credentials, and by default they write only to `OUT_DIR`. The bundled C sources and the crates' own build helpers (`cc`, `pkg-config`) were not audited.
- Two residual risks for release builds (Phase 1 to decide): `aws-lc-sys` links prebuilt `.obj` files on Windows x86_64 when NASM is missing, so install NASM there; and environment variables or an installed AWS-LC can replace the bundled libraries, so set `AWS_LC_SYS_USE_SYSTEM=0` and leave `LIBSQLITE3_SYS_USE_PKG_CONFIG` unset.
- `gitleaks` is now needed for the pre-commit hook (`brew install gitleaks`).
- Still not covered, as R4 noted: concurrent reservation of daily tokens and SPA XSS sinks.
