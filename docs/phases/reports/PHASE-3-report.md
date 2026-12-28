# Phase 3 report: Manthan Server v1

**Status:** written 2026-12-29, **waits for the user's approval.** All workstreams are merged to `main`.
**Date:** 2026-12-29, checked on `main` at `ed7b0e2`. The item-by-item check is in
[`PHASE-3-evidence/verification-final.md`](PHASE-3-evidence/verification-final.md). The other
evidence files are in [`PHASE-3-evidence/`](PHASE-3-evidence/). They contain no keys, host names or
local paths.

## Summary

Manthan Server is now a multi-user platform. It has authenticator apps, passkeys, email links and
codes, five social sign-ins, any OpenID Connect provider and LDAP. It has organisations with roles,
plan quotas, budgets and SCIM, plus vLLM and SGLang engines on GPU workers that register themselves,
with smarter routing. Cluster mode runs on PostgreSQL and Valkey. There are Docker images, a compose
stack and a Helm chart, a web chat at `/chat`, rerank, transcription, image input and the Files API,
client libraries for Python, TypeScript and Rust, and the launch-readiness work (abuse reports,
moderation, ban commands, status page, monitoring, legal drafts, licence and security reviews).

Of the 54 checklist items, 51 are done, 1 is partly done and 2 wait for the user. The one partly
done is **SAML 2.0**, which is not built: no XML-signature library passes `cargo deny`. The two that
wait for the user are publishing the images and reviewing the legal drafts.

On real GPUs, one RTX 4090 served 50 concurrent requests with a 100 % success rate. Two RTX 4090
workers served 128 concurrent requests: 1,865 of 1,865 succeeded, with p95 latency of 8.4 s, and
when one worker was stopped mid-traffic no chat failed. The live server moved from SQLite to
PostgreSQL 16 on 2026-12-27 and has run there since.

Checks on the report branch: `just check` exit 0 (1,626 Rust tests passed, 0 failed, 5 ignored;
clippy and fmt clean; `cargo deny` ok). The web console has 353 tests and the web chat 208; both pass.
The docs site has 111 pages and 16,684 links, all of which resolve. `just deploy-check` exit 0, and
the 20 Valkey tests pass.

## Exit criteria

| # | Criterion | Result | Evidence |
|---|---|---|---|
| 1 | Each login method works end to end (automated tests + one manual run each) | Partly | Every built method has end-to-end tests against local fakes: authenticator app, passkeys, email link and code, Google, GitHub, Microsoft (tenant issuer), Apple (form post with the name), GitLab, generic OpenID Connect, LDAP (`crates/manthan-auth/tests/providers.rs`, `service/tests/signin.rs`; all passed). **SAML is not built.** The manual runs with real accounts wait until the user registers the provider apps, using the set-up guides in `docs/site/.../admin/providers/` |
| 2 | Two orgs isolated; quotas enforced per plan | Done | `one_org_never_reads_or_changes_another` walks every org route in both directions; chat and files org tests; router admission tests for RPM, daily and monthly tokens, context and concurrent streams; `budgets_refuse_and_alert_once` |
| 3 | vLLM serves ≥ 50 concurrent streams on a GPU; load-test report | Done (evidence file) | [`gpu-load-test-2026-12-25.md`](PHASE-3-evidence/gpu-load-test-2026-12-25.md): 1 × RTX 4090, vLLM, Qwen3-8B through Manthan Server, 50 concurrent, 100 % success, 50 streams. [`gpu-workers-2026-12-26.md`](PHASE-3-evidence/gpu-workers-2026-12-26.md): 2 × RTX 4090 workers, 128 concurrent for 90 s, 1,865/1,865, p50 6.2 s, p95 8.4 s, failover with no failed request. No latency target was agreed beforehand, so these numbers are the baseline |
| 4 | `docker compose up` and `helm install` bring up a working stack from published images | Partly | Both work with locally built images: [`compose-run.md`](PHASE-3-evidence/compose-run.md) (cpu profile on this Mac), [`helm-kind-run.md`](PHASE-3-evidence/helm-kind-run.md) (kind, two gateway replicas in cluster mode). `just deploy-check` passes here. **Images are not published yet**: the user deferred this to the end of the work |
| 5 | Web chat usable by an invited user, with projects, search, edit/regenerate, artifacts, uploads, per-plan admin controls; tools, memory and voice each tested on and off | Done | Live at `/chat` since 2026-12-26. Gateway tests in `gateway/chat.rs` and `chat_tools.rs`; 208 page tests in `web/chat` (voice off, server and browser; tools; phone layout; archive; quota meter); per-plan settings page in the console (`WebChat.tsx`). Run code and MCP connectors are tested with their flags on and off |
| 6 | Python and TypeScript libraries pass their suites against a real server; drift check green in CI | Done | Live suites at merge: Python 18/18, TypeScript 13/13, Rust 4/4. The drift check `snapshots_and_generated_code_are_current` runs in `cargo test` (passed here); CI job `clients` |
| 7 | Launch checklist complete and approved by the user before open sign-up on a public deployment | Waits for the user | Everything to build for the checklist is built: abuse reports, moderation, ban commands, CAPTCHA, status page, monitoring, runbooks, licence review, security review with its mediums fixed. Still to do: the user reviews the legal drafts and turns on Turnstile. Sign-up stays `invite_only` |

## What to try

On the live server, at your `public_url`:

1. **Web chat**: open `/chat` and sign in. Start a chat, pick a model, stop an answer partway, edit
   a question to make a branch ("2/2"), make a project with custom instructions, search your chats,
   share a chat, and export it.
2. **Console**: open the console (the sign-in page leads there). Look at **Organisations**
   (members, teams, SCIM), **Settings → Web chat** (per-plan chat features), **People → Reports**,
   **Models → Workers**, **Usage** and **Settings → Sign-in methods**. New features are off by
   default. Turn one on under **Settings → Feature flags** to try it, for example `abuse.reports.enabled`,
   `features.account_export`, `ops.status_page.enabled`, or the run code and connector flags (see
   `admin/run-code.md`; run code also needs Docker).
3. **Docs**: open `/docs`. The new sections are *Admin* (sign-in providers, organisations, SCIM,
   GPU workers, cluster, monitoring, abuse reports, moderation, database copy), *Deploy* (Docker,
   compose, Kubernetes, image registry, Cloudflare Tunnel) and *Client libraries*.
4. **CLI**: `manthan login <public_url>`, then `manthan` in a small project. The CLI round fixed 21
   defects ([`cli-audit.md`](PHASE-3-evidence/cli-audit.md)). Thinking is now shown apart from the
   answer.
5. **Server tools** (with the server stopped, on a copy): `manthan-server db copy --to-file <file with the PostgreSQL URL> --dry-run` counts
   what a SQLite → PostgreSQL copy would move. `manthan-server admin disable-user <email>` is the
   ban command.

## Workstreams

| WS | What | Merge on `main` |
|---|---|---|
| 3.0 | Contract: schema for orgs, sign-in, chat and cluster; traits with fakes; routes in the OpenAPI list; flags; spec `server-v1.md`; ADR-0020, ADR-0021 | `d263a58` |
| 3.A | Authenticator apps with recovery codes, passkeys, email link and code, Google, GitHub, Microsoft, Apple, GitLab, any OpenID Connect provider, LDAP/AD, JIT accounts and group mapping, sealed secrets, admin provider editor, set-up guides | `966baf3` |
| 3.B | Organisations, teams, roles, per-key scopes, monthly quotas, org budgets and alerts, SCIM 2.0, usage dashboards | `4486325` |
| 3.C | vLLM and SGLang (sidecar or remote), self-registering workers with heartbeats, tool-call normalisation, prefix and KV-aware routing, LoRA, fallback, `/v1/responses`, `/v1/messages` | `2154cf2` |
| 3.D | Cluster mode: PostgreSQL, Valkey (own client), two replicas, leader lease, S3 file storage | `d422fcd` |
| 3.E | Images (server, slim, CUDA/ROCm workers), image workflow with SBOM and keyless signing (no push), compose stack, Helm chart, Cloudflare Tunnel option | `67bdcc5` |
| 3.F | Web chat at `/chat`: conversations, branches, projects, sharing, artifacts, memory, voice, web search, thinking | `ed5b367` |
| 3.G | Rerank, audio transcription (whisper.cpp), Files API, image links in chat | `f4fd404` |
| 3.H | Client libraries for Python, TypeScript and Rust, generated from the OpenAPI list | `a07837c` |
| 3.L | Legal drafts, abuse controls, uptime and incident runbooks, model licence review, security review | `6f3c7ed` |
| 3.V | Verification (`97a18c3`, 2026-12-26) and this report | this branch |

Every merge was reviewed by a separate reviewer and the findings were fixed. All commits carry the
user's git identity and no AI attribution.

## Also merged during Phase 3

- **One theme** for the front page, sign-in, console, chat and docs, with a light, dark or system
  picker saved on the account: `8479e46`, `953f8b2`.
- **Fixes after the first GPU run**: thinking text split from the answer, readiness for
  worker-only models, the `reasoning` capability, the console Workers page (`7f3568e`); refused
  requests counted per minute (`c62ee9f`).
- **CLI quality rounds**: `0444c78`, `62511a1` (21 defects fixed with terminal end-to-end tests;
  redraw went from 47 ms to 2 ms a frame).
- **Gap round after the first verification**: console pages for organisations and web chat plans,
  plus chat component tests (`f166044`); registry guide, plan labels, CI jobs, Apple and Microsoft
  fakes, budget email (`af9f2f5`); concurrency slots and chat stop across replicas, plus
  `/admin/cluster` (`e393026`); abuse reports, moderation check and ban commands (`03c0eab`).
- **Monitoring**: Prometheus, Alertmanager and Grafana for one server, plus the chart's alert rules
  (`90cb10f`).
- **Database copy and the live move**: `manthan-server db copy` copies a SQLite database into
  PostgreSQL and checks every row (`8484359`). The live server moved to PostgreSQL 16 the same night,
  on its own instance with a login service: 3,672 rows in 43 tables were copied and checked. The
  SQLite file is kept for rolling back (`0104397`).
- **Chat tools**: run code in a throwaway container, and MCP connectors with sealed tokens, both
  off by default (`2a7e13b`).
- **Open-request round, 2026-12-28**: all of these were merged:
  - web chat tests (80 → 208), and an answer still being written now survives leaving the page (`bdcf5e1`)
  - spec text for the open rows (`7897a9d`)
  - self-service data export and account deletion, the console warning for providers that trust email, and `fetch_page` range tests (`970de39`)
  - sign-in, sign-up, CAPTCHA, readiness and build metrics with alerts; the worker network allow-list and wrong-token counts; `server.internal_hosts`; a `doctor` check for plain-HTTP workers; the built-in status page (`a55701c`)
  - searches skip key files (`0b9db4f`); the console offers the rerank and transcription capabilities (`837a6d0`); the server ignores the client libraries' environment variables (`8e03a10`)

## Evidence

- **GPU, one card**: 1 × RTX 4090, vLLM, Qwen3-8B, 50 concurrent, 100 % success
  ([`gpu-load-test-2026-12-25.md`](PHASE-3-evidence/gpu-load-test-2026-12-25.md)).
- **GPU, two workers**: 2 × RTX 4090, 128 concurrent, 1,865/1,865, even split, failover with no
  failed request ([`gpu-workers-2026-12-26.md`](PHASE-3-evidence/gpu-workers-2026-12-26.md)).
- **Compose** on this Mac, cpu profile ([`compose-run.md`](PHASE-3-evidence/compose-run.md)).
- **Helm on kind**, two replicas in cluster mode ([`helm-kind-run.md`](PHASE-3-evidence/helm-kind-run.md)).
- **CLI audit**: 21 defects found and fixed ([`cli-audit.md`](PHASE-3-evidence/cli-audit.md)).
- **Security review**: 0 high, 3 medium, 5 low found. All mediums and lows were fixed since
  ([`security-review.md`](PHASE-3-evidence/security-review.md); the fixes are listed in
  `verification-final.md` § 3.L).
- **Model licences** for every model served or suggested ([`model-licences.md`](PHASE-3-evidence/model-licences.md)).
- **Abuse controls** ([`abuse-controls.md`](PHASE-3-evidence/abuse-controls.md)).
- **A model in Docker on this Mac** (allowed by the user for testing, 2026-12-27): Qwen3 4B
  Thinking ran on llama.cpp from the `manthan-server:local` image, CPU only (about 21 tokens a
  second, 4.4 GB), as an `openai_compat` model. Chat, streaming and tool calls passed through
  Manthan Server. Recorded in `PHASE-3-status.md`; native Metal stays the default for serving.
- **Verification**: [`verification.md`](PHASE-3-evidence/verification.md) (2026-12-26) and
  [`verification-final.md`](PHASE-3-evidence/verification-final.md) (2026-12-29), plus the
  request triage [`open-requests-triage.md`](PHASE-3-evidence/open-requests-triage.md).

## Known issues

- **SAML 2.0 is not built.** Its metadata route answers 403 while its flag is off, and 501 once it
  is on. See "Decisions".
- **No manual sign-in with real provider accounts yet**, and no published images (criteria 1 and 4).
- **Images**: only the arm64 server image was ever built. The amd64 image and the CUDA/ROCm worker
  images are only linted, and the SBOM and signing steps have never run (they run on the first
  version tag).
- **No agreed latency target** for the GPU runs; the numbers above are the baseline.
- **Cluster details**: the refresh-token retry window is kept per replica, so a load balancer must
  not retry `POST /auth/refresh` on another one (request 314). The worker sweep and the
  stored-response purge run on every replica, not under the leader lease (211). A chat tool's
  "Allow once" that lands on another replica is not forwarded, so the call is refused at its
  timeout (349).
- **Chat tools**: connectors sign in with client credentials only, not with OAuth per person (349).
  Using uploaded files by id inside chat messages, and streaming transcriptions, are left for later
  (177).
- **Left for later** (server spec § 13):
  - more console and account API: sessions list, profile edits, all-keys list, invite preview, stats extras (122–128, 156)
  - Amazon SES mail, bounce webhooks and an outbox (131)
  - linking a provider from the account page, and `doctor` listing stale passkeys (157)
  - routing metrics registered with help text (214)
  - `POST /v1/tokenize` (99)
  - turning off Qwen-style thinking through `chat_template_kwargs`, which needs a decision (196, 223)
- **Paperwork drift**:
  - request row 108 (a Phase 2 spec note) is still `Open`
  - server spec § 13 still lists the console capability picker, which `837a6d0` built
  - `security-review.md` still shows its findings as open; the fixes are recorded in `verification-final.md`
- **Not re-run for this report**: the PostgreSQL suites (they run in CI and ran at each merge; this
  check did not start any PostgreSQL), the live client-library suites, and the GPU, compose and kind
  runs.
- **A pen test by a person** is still advised before open sign-up.

## Decisions for the user

The user chose to leave these five items for the end of the whole work, not Phase 3
(`PHASE-3-status.md`, "Pending until the end of the whole work"). They do not block this report:

1. **Turnstile on the live server**: save the secret key to the file the config names, then the
   coordinator adds the `[auth.turnstile]` section back and checks sign-up.
2. **Publish the Docker images**: create the repositories, an access token and the GitHub variables;
   then a version tag runs the image workflow (`deploy/image-registry.md`).
3. **Monitoring and alerts on this Mac** (`deploy/monitoring/`): needs an address for alert emails
   and an SMTP password file.
4. **SAML sign-in**: the advice is that it is not needed now. It waits for an XML-signature library
   that passes `cargo deny` (request 155). Any OIDC provider covers most company sign-ins.
5. **Publish the client libraries** to PyPI, npm and crates.io, and choose their names.

Also, for the user to confirm:

6. **Contract additions** accepted by the coordinator during the open-request round:
   `SessionRepo::families_of` (sessions in the data export), `Accounts::confirm_recent_login` and
   `Accounts::delete_own_account` (account deletion). They are recorded in `docs/specs/interfaces.md`,
   `api.md` and `server-v1.md`.
7. **CLAUDE.md wording**: it says inference runs "never in Docker on the Mac". Since you allowed a
   model in Docker for testing, it could say "never in Docker on the Mac for serving".

## Next phase

**Phase 4 (Agent v1)** covers the OS sandbox and auto mode, MCP, hooks, skills, subagents, full
context management and the app-server protocol. It started on 2026-12-28, at the user's request to
keep developing continuously. This Phase 3 report still needs the user's approval.
