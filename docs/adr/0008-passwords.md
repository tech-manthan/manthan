# ADR-0008: Passwords: Argon2id with OWASP parameters

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §1.3; PHASE-0 table)

## Context

Email + password is the first login method (Phase 1). Password hashes must resist offline
cracking if the database leaks, while hashing must not let an internet attacker exhaust CPU or
memory on a 16 GB fanless Mac (threat model: credential stuffing, resource exhaustion).

## Decision

- Hash with **Argon2id** using the RustCrypto **`argon2`** crate (MIT/Apache-2.0).
- Parameters: **m = 19456 KiB (19 MiB), t = 2, p = 1**, 16-byte random salt, 32-byte output.
  This is the OWASP Password Storage Cheat Sheet minimum configuration (checked 2026-12-19:
  "Argon2id with a minimum configuration of 19 MiB of memory, an iteration count of 2, and 1
  degree of parallelism"; equivalent alternatives m=47104/t=1, m=12288/t=3, m=9216/t=4,
  m=7168/t=5, all p=1). We set the values explicitly instead of relying on crate defaults.
- Stored as a **PHC string** (`$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>`) in
  `credentials_password`, so parameters travel with each hash.
- **Rehash on login** when stored parameters are weaker than the current ones.
- Parameters live in config (`[auth.password]`, ADR-0009) so they can be raised after
  benchmarking; values below the OWASP minimum are rejected at startup.
- Hashing runs in `spawn_blocking`, behind a **semaphore** limiting concurrent hashes (configurable;
  small default such as 4) so login floods queue instead of exhausting memory. Login is also
  rate-limited per IP and per account (flags).
- Unknown e-mail addresses still run a verify against a fixed dummy hash, so response time does
  not reveal whether an account exists.
- Password policy: minimum 8 characters (NIST SP 800-63B guidance), maximum 128 to bound work, no
  composition rules; a breached-password check against a bundled offline list is on
  by default in Phase 1 (flag `auth.password.breached_check`; red team R4-4).
- No pepper for now. Adding one later (a secret-file key, never in the DB) needs an ADR update.

## Consequences

- About 19 MiB and tens of milliseconds per hash; with the semaphore, worst-case hashing memory is
  bounded (4 × 19 MiB).
- PHC strings make parameter upgrades and future algorithm changes transparent.
- Hash timing must be benchmarked on the M4 in Phase 1 and recorded; raise `m`/`t` if login stays
  fast enough.

## Alternatives considered

- **bcrypt:** older, 72-byte input limit, not memory-hard.
- **scrypt:** acceptable fallback per OWASP, but Argon2id is the first recommendation.
- **PBKDF2:** only needed for FIPS-140; weak against GPUs at reasonable cost.
- **No passwords (passkeys / magic links only):** planned as extra methods (Phase 3), but password
  login is the simplest first method for invited testers.
