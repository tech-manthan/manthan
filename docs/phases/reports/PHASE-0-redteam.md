# Phase 0 red-team results

Red-team pass requested by the user on 2026-12-19, after Phase 0 approval. Five attacker agents ran on this Mac, all locally: R1 protocol types, R2 database, R3 tooling/supply chain/CI, R4 design (auth/flags/quotas), R5 live llama-server sidecar. Fixes land on branch `fix/p0-redteam`; the Phase 1 coordinator merges it.

Status per finding: **Open**, **Fixed** (commit) or **Accepted** (reason).

## R4: design review (read-only)

| ID | Sev | Finding | Fix to apply (spec) | Status |
|---|---|---|---|---|
| R4-1 | High | A stolen JWT or refresh cookie mints a 365-day API key that survives password reset | api.md: `POST /v1/me/api-keys` needs `current_password` or `auth_time` ≤ 5 min (ADR-0007 `auth_time` claim). Password reset revokes all API keys; password change offers it, on by default. Device sessions cannot create keys or invites. Email on key creation. Add T-SESS-06 | Open |
| R4-2 | High | Device-flow phishing gives the attacker a full admin session | Device sessions get 403 `device_session_not_allowed` on `/admin/*` (flag `auth.device_flow.allow_admin`, default false). No `verification_uri_complete` pre-fill for admins. Warning on the approve page. T-DEV-01 raised to High | Open |
| R4-3 | High | A leaked admin invite gives instant, unverified admin; a second admin survives the reset | `role=admin` invites must be email-locked with `max_uses=1`. Unverified users get 403 `email_not_verified` on `/admin/*` and `/v1/me/invites`. Audit alert when an admin user is created. T-SIGN-05 raised | Open |
| R4-4 | Med-High | IPv6 address rotation defeats per-IP limits, allowing distributed password guessing | Per-IP buckets keyed on IPv4 /32 and IPv6 /64. New flag `auth.login.max_failures_per_account_global`; past it, require CAPTCHA (no lockout). Breached-password check moved earlier | Open |
| R4-5 | Med | Another macOS user on loopback counts as a trusted proxy and can spoof X-Forwarded-For | With a tunnel provider, listen on a 0600 Unix socket, or require a proxy shared-secret header (`server.proxy_secret_file`). Add T-LOCAL-03 | Open |
| R4-6 | Med | A lost refresh response revokes the whole token family | Idempotent replay for 10 s: the same old token from the same client returns the same successor if it is unused. Revoke only if the successor was used | Open |
| R4-7 | Low | `account_disabled` confirms the password was correct | Return `invalid_credentials`; record "disabled" only in the audit log | Open |
| R4-8 | Low | CSRF cookie lacks the `__Host-` prefix | Rename to `__Host-manthan_csrf` | Open |

Not covered by R4: concurrent reservation of daily tokens, SSE header injection, SPA XSS sinks.

## R1: protocol crate (reproduced; PoC in scratchpad `redteam/r1-protocol/`)

| ID | Sev | Finding | Fix to apply | Status |
|---|---|---|---|---|
| R1-1 | High | Parsing amplifies memory 60×+: untagged/tagged/flatten serde buffers values (`chat.rs:100,177,188`, `common.rs:102`). A 2 MiB body peaked at 136 MiB RSS; 64 MiB bodies reached 3.3 GB and 7.2 s | Cap `limits.max_request_bytes` at about 8 MiB. Count limits enforced while parsing (messages, parts, token batches, extra keys ≤ 64). `ContentPart` gets a visitor that reads `type` first. Parse concurrency bounded by a semaphore | Open |
| R1-2 | High | Every llama.cpp control parameter (`n_predict:-1`, `id_slot`, `lora`, `n_probs`, `ignore_eos`, `samplers`, `grammar`…) survives in `extra` and is re-serialized | Request `extra` is never serialized (`skip_serializing`/private); `backend_params(allow)` is the only way out. These keys are forbidden in `api.extra_params_allowlist`. Nested `extra` in messages and tools is stripped. Add a test | Open |
| R1-3 | Med | SSE injection: `Comment` containing `\n\n` adds an event; `parse_sse` ignores a lone `\r`, so backend bytes pass through unchecked; multi-line `Data` breaks the frame | `to_wire` rejects `\r`/`\n` in comments and emits one `data:` line per line. `parse_sse` handles CR/LF/CRLF. Backend comments are never relayed; frames are rebuilt | Open |
| R1-4 | Low | Big integers are silently turned into floats on re-serialization | Allow-listed parameters validated by type and range before forwarding | Open |
| R1-5 | Low | No range checks (`top_logprobs:255`, `logit_bias` ±1e308 or non-numeric keys, `n`, `best_of`) | A `validate()` on each request → `invalid_body` with `param` | Open |
| R1-6 | Low | Nil and max UUIDs parse as IDs | `FromStr` rejects UUIDs that are not v7 | Open |

## R2: database schema (reproduced on SQLite 3.51 and a throwaway Postgres 16)

| ID | Sev | Finding | Fix to apply | Status |
|---|---|---|---|---|
| R2-1 | High | `usage_events` token/ms columns are `INTEGER` (32-bit on Postgres) but `u32` in Rust: 3e9 → "integer out of range" fails the whole batch | `BIGINT`, or CHECK 0..2^31-1 and clamp; test both engines at `u32::MAX` | Open |
| R2-2 | High | Negative token counts accepted, which lowers the daily quota sum | CHECK `>= 0` on every counter and duration | Open |
| R2-3 | High | `ON DELETE CASCADE` on `usage_events.user_id` and `invite_redemptions.*`: deleting a user wipes billing and abuse history | `RESTRICT`; erasure becomes an explicit anonymise step | Open |
| R2-4 | High | `max_uses` holds only with the exact conditional UPDATE; read-then-write over-redeems | Repository rule + concurrent test on both engines | Open |
| R2-5 | Med | A refresh token can have two children; `family_id` not tied to the user | Partial unique index on `sessions(parent_id)`; CHECK pairing `revoked_at` with `revoked_reason` | Open |
| R2-6 | Med | SQLite accepts text in BIGINT/bool columns (`expires_at='never'` never expires) | Portable range CHECKs on time columns; `enabled IN (0,1)`; consider STRICT tables | Open |
| R2-7 | Med | Email uniqueness relies on normalization; `lower()`/`LIKE` differ between engines | Normalize only in Rust (NFC, trim, lowercase); CHECK trimmed and lowercase; never `lower()`/`LIKE` for identity | Open |
| R2-8 | Med | Alias may equal a model name, aliases differ only by case, and an alias can point to a soft-deleted model | `soft_delete` repoints or deletes aliases in one transaction; resolve with `deleted_at IS NULL`; lowercase-only alias rule | Open |
| R2-9 | Med | A soft-deleted user's key or token still resolves at the DB level | Every credential lookup joins `users` with `deleted_at IS NULL AND status='active'` | Open |
| R2-10 | Low | CHECK gaps: expiry before creation, approved device code with no user, negative interval, unpaired revoked fields, non-hex hashes, empty ids, non-JSON text | Add the listed CHECKs | Open |
| R2-11 | Low | Text ordering differs between engines | Paginate by UUIDv7 `id` only; no millisecond arithmetic in SQL | Open |

## R3: tooling, supply chain, CI (tested in a clone; no real downloads)

| ID | Sev | Finding | Fix to apply | Status |
|---|---|---|---|---|
| R3-1 | Med | A pre-placed `.part` symlink makes `download-models.sh` append downloaded bytes to any user-writable file (e.g. `~/.zshrc`) before the checksum runs; `mv` into a symlinked directory | Refuse symlinks for `.part` and `dest`; download to a `mktemp` file in the models dir; `mv` that will not follow links; models dir created 0700 and refused if group- or world-writable | Open |
| R3-2 | Low | curl allows http and redirects to http, so `HF_TOKEN` could travel in cleartext | `--proto '=https' --proto-redir '=https' --tlsv1.2`; reject a non-https `HF_ENDPOINT` | Open |
| R3-3 | Low | lefthook: a staged directory name can inject cargo flags (`--config` with a `rustc-wrapper`) | Validate crate names `^[a-z0-9_-]+$` and require `crates/<name>/Cargo.toml`; pass `--package=<name>` | Open |
| R3-4 | Low | `justfile` recipes paste arguments into bash unquoted (`$(…)` runs; spaces split paths) | `set positional-arguments` + `"$@"` | Open |
| R3-5 | Low | `render_diagrams.py` fetches mermaid-cli unpinned and runs Chrome with `--no-sandbox` | Pin the exact version; drop `--no-sandbox` on macOS | Open |
| R3-6 | Low | Floating `docker://rhysd/actionlint:1.7.12` tag and `channel = "stable"` toolchain | Pin the docker image by digest; pin `channel = "1.100.1"` | Open |
| R3-7 | Info | `.gitignore` misses `manthan.toml`/`*.local.toml`, `*.p12`, `id_rsa*`, `.envrc`, `credentials*.json`, `*.db`/`*.sqlite*`, `.claude/settings.local.json` | Add the patterns; gitleaks in pre-commit or CI | Open |
| R3-8 | Info | cargo-deny has no build-script policy | `[bans.build]` allow-list for build scripts; `executables = "deny"` | Open |
| R3-9 | Info | The plist template's `sed` substitution is not escaped | Generate the plist with `plutil`/`PlistBuddy` | Open |

Held up: hard-coded hashes and sizes, name whitelist, quoting, no `pull_request_target`, SHA-pinned actions, read-only permissions, main-only cache saves, no secrets in history.
