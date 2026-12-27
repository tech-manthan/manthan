# Open request rows: triage (2026-12-27)

Every row of `docs/phases/requests.md` whose status started with `Open`, except 233–238, 262 and
356–359 (owned by other agents). The status cell text is a proposal for the coordinator, who
merges it into `requests.md`. Evidence is the current code on `main` at `0104397`. "agent spec"
means `docs/specs/agent-interfaces.md`; "server spec" means `docs/specs/server-v1.md`.

## Rows where the code and the row (or the spec) disagree

- **105 (3), 107 (5)**: the search tools' copy of the secret list
  (`crates/manthan-tools/src/sensitive.rs:14-50`) does not have `*.key`, `*.p12`, `*.pfx` or
  `.vault-token`. The permission engine denies all of them
  (`crates/manthan-permissions/src/sensitive.rs:13-15,50`). So `grep`/`glob` over a project still
  return the contents of `server.key` or `cert.p12`. This needs a small code fix in
  `manthan-tools`. I did not make it, because this task changes docs only.
- **183**: still a real bug. The server reads every `MANTHAN_*` variable as config
  (`crates/manthan-config/src/load.rs:19-25,365-372`, which skips only `MANTHAN_CLI_`,
  `MANTHAN_DOCTOR_`, `MANTHAN_FLAG_` and `MANTHAN_CONFIG`). The docs now tell people to export
  `MANTHAN_BASE_URL` / `MANTHAN_API_KEY` on 57 lines across 11 pages, up from 19 on the Connect
  pages. That breaks `manthan-server` in the same shell. Someone has to choose the fix: the
  loader skips those two names, or the docs use other names.
- **211**: the server spec said the worker sweep and the stored-response purge run on the leader.
  They run on every replica (`crates/manthan-server/src/boot.rs:489-490`,
  `crates/manthan-gateway/src/workers.rs:320-337`, `responses_api.rs:792-800`). The spec also
  listed budget alerts as a leader job, but they are not leader-only. I changed the spec to match
  the code. Moving both jobs under the leader lock is left for later.
- **174**: the capabilities `rerank` and `transcription` exist in config, catalogue and admin API.
  The console's picker still lacks them (`web/admin/src/lib/validate.ts:37`).
- **agent spec defaults**: the spec said `[ui] show_reasoning = true`. The code default is
  `false` (`crates/manthan-agent-core/src/config.rs`, `UiConfig::default`). I changed the spec.
  The spec also said "always allow" writes `settings.json`. The engine's layer is still `Project`
  (`crates/manthan-permissions/src/engine.rs:25`), but the CLI writes `settings.local.json`
  through `LocalAlways` (`crates/manthan-cli/src/approval.rs:98-181`). The spec now says both.
- **125**: the spec said "Forgot password is a form on `/login`". It is its own route,
  `forgot-password` (`web/admin/src/app/router.tsx:102`). I changed the spec.
- **93, 106, 115, 116** (user decisions): the Phase 2 report kept the recommended behaviour
  "unless the user says otherwise", and the user approved Phase 2 without changing it. I propose
  `Accepted`. If the coordinator wants the user's explicit word, these four stay `Open (user
  decision)`.
- **266**: the user allowed a model in Docker on this Mac for testing on 2026-12-27
  (`PHASE-3-status.md`, pending list). CLAUDE.md still says "never in Docker on the Mac"; the
  coordinator may want to change it to "never for serving". I did not edit CLAUDE.md.

## Row 31 (report only)

`fix/p0-redteam` is not an ancestor of `main` (`git merge-base --is-ancestor` fails; `git log
main..fix/p0-redteam` lists 75 commits, most of them the same Phase 0 history with different
hashes). `git cherry main fix/p0-redteam` shows that 64 of its 66 own commits have an equal patch
on `main`. Its red-team fixes reached `main` through `c6d42bc merge: P0 red-team contract fixes`,
`b61df00`, `7481395`, `49ffdf5`, `bf1a5dd` and `e0a06b3`. The two left are `c67db29 chore: Phase
0.A repo and workspace skeleton` and `42d393b build: start Phase 1 contract step`, which `main`
has in its own versions. Nothing of the branch is missing in substance. Proposed status: `Done
(content merged via c6d42bc and follow-up commits; the branch itself can be deleted)`.

## Table

| Row | Proposed status cell | What I changed | Evidence |
|---|---|---|---|
| 93 | Accepted (kept as recommended in the Phase 2 report, which the user approved: "always allow" goes to the git-ignored `.manthan/settings.local.json`) | agent spec § Permissions, `record` | `crates/manthan-cli/src/approval.rs:98-181`; `crates/manthan-cli/src/runtime.rs:143` |
| 96 | Done (merged with the store) | none | `crates/manthan-store/Cargo.toml:17` |
| 97 | Done (keys built by core; recorded in agent spec § Config and § Store) | agent spec § Config (`[store]`, `[context]` keys), § Store | `crates/manthan-agent-core/src/config.rs` (`StoreConfig`, `ContextConfig`), `setup.rs` `open_stores` |
| 98 | Done (recorded in agent spec § Store) | agent spec § Store | `crates/manthan-store/src/memory_fs.rs:33,296`; `sqlite.rs:93-104,319,598`; `transcript.rs:119-130,213`; `paths.rs:14-142` |
| 99 | Accepted (left for later: agent spec § Left for later, server spec § 13) | agent spec § Providers (token counting) and § Left for later; server spec § 13 | no tokenize route in `crates/manthan-gateway/src/app.rs`; provider estimates on 404/405, `crates/manthan-providers/src/openai.rs:187-193` |
| 100 | Done (recorded in agent spec § Providers and § Config) | agent spec § Providers (`ProviderConfig`, `Credentials`), config example | `crates/manthan-providers/src/config.rs:36-116`; `credentials.rs:54-82`; `anthropic.rs:46`; `http.rs:26-33` |
| 101 | Accepted (not needed now; additive later) | agent spec § Providers, § Left for later | `crates/manthan-providers/src/anthropic.rs:27` |
| 102 | Done (merged) | none | `crates/manthan-tools/Cargo.toml:38` |
| 103 | Done (recorded in agent spec § Tools and § Config) | agent spec § Tools, config example | `crates/manthan-tools/src/config.rs:10-74`; `bash.rs:778-784`; `web_fetch.rs:3,160-161` |
| 104 | Done (core closes shells through `ThreadResource`; recorded) | agent spec § Agent core | `crates/manthan-agent-core/src/setup.rs:18-49` |
| 105 | Done (1, 2, 4, 5 built and recorded; one shared secret list and clearing shell functions left for later, agent spec § Left for later; the search copy lacks four entries, see above) | agent spec § Tools, § Permissions, § Left for later | `crates/manthan-tools/src/paths.rs:50-63`; `config.rs:60-74`; `setup.rs:53-62`; `sensitive.rs:14-50` vs `crates/manthan-permissions/src/sensitive.rs:9-58` |
| 106 | Accepted (kept as recommended in the Phase 2 report, which the user approved: untrusted project settings only tighten until "Trust this folder?" is answered yes) | agent spec § Permissions (project trust) | `crates/manthan-permissions/src/engine.rs:83-95,258` |
| 107 | Done (recorded in agent spec § Permissions; `acceptEdits` spelling and one shared list left for later) | agent spec § Permissions, § Left for later | `crates/manthan-permissions/src/engine.rs:1023-1025,1081`; `sensitive.rs:13-50`; `commands.rs:76-92` |
| 109 | Done (shell without rc files and with aliases off before each command; grep and glob skip secret files) | agent spec § Tools | `crates/manthan-tools/src/bash.rs:3,221-222,589-592`; `sensitive.rs:1-3` |
| 110 | Done (recorded in agent spec § Agent core and § Config; a default `Tool::close_thread` left for later) | agent spec § Agent core, § Tools (descriptions), config example, § Left for later | `crates/manthan-agent-core/src/config.rs:33-140`; `setup.rs`; `prompts/v1/tools/*.md` |
| 111 | Accepted (left for later: mention attachments in the transcript, agent spec § Left for later; the other notes recorded in § Protocol) | agent spec § Protocol, § Left for later | `crates/manthan-agent-protocol/src/item.rs:33-36` (no `attachments`); `crates/manthan-agent-core/src/turn.rs:623` |
| 113 | Done (crate-homes row changed) | agent spec § Crate homes | `evals/runner/Cargo.toml:15-19` |
| 114 | Done (merged) | none | `crates/manthan-cli/Cargo.toml:19-27` |
| 115 | Accepted (as row 93; the CLI wrapper `LocalAlways` stays) | agent spec § Permissions | `crates/manthan-permissions/src/engine.rs:25`; `crates/manthan-cli/src/approval.rs:98` |
| 116 | Accepted (as row 106; recorded in agent spec § CLI) | agent spec § CLI (trust) | `crates/manthan-cli/src/trust.rs:5,20`; `runtime.rs:97,140` |
| 117 | Accepted (left for later: `rules` list on the decisions, agent spec § Left for later; the TUI workaround is recorded in § Protocol) | agent spec § Protocol, § Left for later | `crates/manthan-agent-protocol/src/item.rs:214-216`; `crates/manthan-cli/src/tui/app.rs:1870,1993` |
| 118 | Done (recorded in agent spec § CLI and § Config) | agent spec § CLI, § Config (environment, credentials, home files) | `crates/manthan-cli/src/cli.rs:36-168`; `config.rs:26-29`; `exec.rs:11,44`; `server.rs:14`; `flags.rs:29-49` |
| 122 | Accepted (left for later: server spec § 13) | server spec § 13 | `crates/manthan-protocol/src/manthan/admin.rs:391-455` (no such fields) |
| 123 | Accepted (left for later: server spec § 13) | server spec § 13 | `crates/manthan-gateway/src/app.rs:300` (`/v1/me` GET only; no `/v1/me/sessions`) |
| 124 | Accepted (left for later: server spec § 13) | server spec § 13 | `crates/manthan-gateway/src/app.rs:458-459` (only per-user list and delete) |
| 125 | Done (routes recorded in api.md § Browser pages) | `docs/specs/api.md` § Browser pages | `web/admin/src/app/router.tsx:92-206` |
| 126 | Accepted (left for later: server spec § 13) | server spec § 13 (console and tooling) | `.github/workflows/ci.yml:13,271`; `tests/e2e/tests/e2e/threat_catalogue.rs:95` |
| 127 | Accepted (left for later: server spec § 13) | server spec § 13 | no `/auth/invites/preview` in `crates/manthan-gateway/src/app.rs` |
| 128 | Accepted (left for later: server spec § 13; email status and test mail are built, row 130) | server spec § 13 | `crates/manthan-gateway/src/app.rs:509-510`; `crates/manthan-db/src/rows.rs:790-800` (no `hour`) |
| 130 | Done (already in interfaces.md, api.md, config.md, flags.md and ADR-0016) | none | `docs/specs/interfaces.md:216-219`; `config.md:163-167`; `flags.md:128-129`; `docs/adr/0016-observability.md:64-65` |
| 131 | Accepted (left for later: server spec § 13, Email) | server spec § 13 | no SES mailer, outbox or `email` command in `crates/manthan-auth`, `crates/manthan-server` |
| 134 | Done (merged) | none | `.github/workflows/ci.yml:16`; `justfile:81,85` |
| 137 | Accepted (kept: CSS code splitting stays off; turning it on needs the bundle check and the CSP checked first) | none | `web/admin/vite.config.ts:58` |
| 139 | Done (recorded in agent spec § CLI and § Config) | agent spec § CLI, `[ui]` example | `crates/manthan-agent-core/src/config.rs` (`UiConfig`); `crates/manthan-cli/src/cli.rs:55`; `tui/history.rs:11` |
| 140 | Accepted (left for later: agent spec § Left for later) | agent spec § Left for later | `crates/manthan-agent-protocol/src/usage.rs:22-28` |
| 144 | Done (answered by row 200: own RESP2 client in `manthan-cluster`; the S3 file store signs its own requests) | none | `Cargo.toml` members `crates/manthan-cluster`; server spec § 8 (`S3FileStore`) |
| 145 | Done (row 190: the gateway depends on `manthan-tools`) | none | `crates/manthan-gateway/Cargo.toml:25,63` |
| 147 | Done (recorded in agent spec § CLI and § Config; `Op::SetTitle` left for later) | agent spec § CLI, `[ui]` example, § Left for later | `crates/manthan-agent-core/src/config.rs:181-201`; slash commands in `crates/manthan-cli/src/tui/` |
| 150 | Done (dependencies on main; server spec § 12 lists the choice) | none | `Cargo.toml:88-92` |
| 151 | Done (recorded in server spec § 3) | server spec § 3, Code shape | `crates/manthan-db/src/identity.rs:274-276` |
| 152 | Done (recorded in server spec § 3) | server spec § 3, Code shape | `crates/manthan-auth/src/signin.rs:174`; `crates/manthan-gateway/src/state.rs:36`; `edge.rs:146-150` |
| 153 | Done (already in api.md rows 94–96 and errors.md) | server spec § 3, Code shape (setup during sign-in) | `docs/specs/api.md:140-142`; `docs/specs/errors.md` (`last_sign_in_method`) |
| 154 | Done (recorded in server spec § 3) | server spec § 3 | `crates/manthan-auth/src/service/signin/mfa.rs:70` |
| 155 | Accepted (left for later: SAML waits for an XML-signature crate that passes `cargo deny`; server spec § 13 and the PHASE-3-status pending list) | server spec § 13 | `crates/manthan-gateway/src/planned.rs:27-28`; `signin_routes.rs:497` |
| 156 | Accepted (left for later: server spec § 13) | server spec § 13 | `crates/manthan-protocol/src/manthan/me.rs:11-37` (no `two_step`) |
| 157 | Accepted (expired challenges are now purged by the leader job; the rest left for later: server spec § 13) | server spec § 3, § 13 | `crates/manthan-server/src/cluster.rs:369-382` |
| 160 | Done (already in api.md, db-schema.md, errors.md; summary added to server spec § 11) | server spec § 11 | `docs/specs/db-schema.md:305-308`; `errors.md` (`org_role_required`, `last_owner`) |
| 161 | Done (built: live membership checks and `org.content.read` audit) | server spec § 11 | `crates/manthan-gateway/src/chat/access.rs:95-107` |
| 162 | Done (`require_mfa` is enforced at sign-in; budget alert mail exists behind `orgs.budgets.alert_email`) | none | `crates/manthan-auth/src/service/signin/mfa.rs:70`; `docs/specs/flags.md:308` |
| 170 | Done (recorded in db-schema.md and server spec § 11) | server spec § 11 | `docs/specs/db-schema.md:3,283` |
| 171 | Done (merged) | none | `deny.toml` (multer build script), `crates/manthan-gateway/Cargo.toml` |
| 172 | Done (merged; listed in server spec § 11) | server spec § 11 | `crates/manthan-gateway/src/state.rs:68,72`; `crates/manthan-db/src/repo.rs:490-494` |
| 173 | Accepted (kept: a transcription model is `backend = "llama_server"` with the `transcription` capability, config.md § Whisper sidecar; a `whisper` kind waits for a `models` table rebuild) | none | `docs/specs/config.md:229`; `crates/manthan-config/src/schema.rs:622` |
| 174 | Accepted (built in config, catalogue and admin API; the console picker left for later: server spec § 13) | server spec § 13 | `web/admin/src/lib/validate.ts:37` |
| 175 | Done (in flags.md, config.md and api.md) | none | `docs/specs/flags.md`, `config.md`, `api.md` (`features.vision_remote_urls`, `[images]`) |
| 176 | Done (in test-models.md and the download script) | none | `docs/specs/test-models.md:21-22,80`; `scripts/download-models.sh:48-50` |
| 177 | Accepted (S3 file store and the leader-only upload sweep are built; file ids in chat messages and streaming transcriptions left for later: server spec § 13) | server spec § 13 | `crates/manthan-config/src/schema.rs:658-681`; `crates/manthan-server/src/cluster.rs:348-360`; `docs/specs/api.md:410` (`stream=true` refused) |
| 180 | Done (merged) | none | `Cargo.toml` members `sdk/clients/rust` |
| 181 | Done (merged; `check` runs `clients-unit`) | none | `justfile:10,123-138` |
| 183 | Open (bug still there: see "disagree" above; needs a choice between a loader change and new names in the docs) | none | `crates/manthan-config/src/load.rs:19-25,365-372`; 11 docs pages, 57 lines |
| 184 | Done (rule in `sdk/clients/README.md`; `cargo test` fails on a stale snapshot) | none | `sdk/clients/README.md:13` |
| 185 | Accepted (left for later: publishing waits for the user, PHASE-3-status pending list) | none | `docs/phases/PHASE-3-status.md` § Pending until the end |
| 190 | Done (merged) | none | `crates/manthan-gateway/Cargo.toml:25,63` |
| 191 | Done (recorded in server spec § 11; columns already in db-schema.md) | server spec § 11 | `crates/manthan-db/src/chat.rs:48-53,275`; `files.rs:67-69` |
| 193 | Accepted (current behaviour kept and recorded in server spec § 5: a leaver's share stays live until an owner or admin revokes it; the alternative needs a product decision) | server spec § 5, Share links | `crates/manthan-db/src/chat.rs:318` (only manual `revoke_share`) |
| 195 | Done (row 222: `reasoning` capability) | none | `docs/specs/config.md:267`; `web/admin/src/lib/validate.ts:37` |
| 196 | Accepted (left for later and needs a decision: server spec § 13) | server spec § 13 | `crates/manthan-backends/src/body.rs:146,173-183` (never forwarded) |
| 198 | Accepted (the console's dev proxy now rewrites `Origin`; renaming `MANTHAN_DEV_API` left for later: server spec § 13) | server spec § 13 | `web/admin/vite.config.ts:25-45` |
| 200 | Done (already in server spec § 8) | none | server spec § 8 ("the Valkey client is our own"); `Cargo.toml:97-98` |
| 201 | Done (merged: `ClusterConfig.workers`) | none | `crates/manthan-config/src/schema.rs:47-71` |
| 204 | Done (api.md `/readyz` has the `valkey` check; recorded in server spec § 8) | server spec § 8 | `crates/manthan-gateway/src/health.rs:26-44` |
| 205 | Done (api.md updated; migration 0010 in db-schema.md) | server spec § 8 | `crates/manthan-db/src/repo.rs:164`; `docs/specs/api.md:613` |
| 206 | Done (job runs; recorded in server spec § 8; the live data was checked before the merge, PHASE-3-status 3.D row) | server spec § 8 | `crates/manthan-server/src/cluster.rs:403-430` |
| 207 | Done (chat retention runs as leader job `chat_retention`, with `delete_older_than`) | server spec § 8 | `crates/manthan-server/src/cluster.rs:388-400`; `crates/manthan-gateway/src/chat/retention.rs:24` |
| 210 | Done (merged with row 201) | none | `crates/manthan-config/src/schema.rs:39,71` |
| 211 | Accepted (left for later: server spec § 13; spec corrected to say both jobs run on every replica) | server spec § 7, § 8, § 13 | `crates/manthan-server/src/boot.rs:489-490`; `crates/manthan-gateway/src/workers.rs:320-337` |
| 212 | Done (merged; listed in server spec § 11) | server spec § 11 | `crates/manthan-router/src/router.rs:43-62`; `crates/manthan-gateway/src/sse.rs:48-57` |
| 214 | Done (listed in ADR-0016; registering them in `manthan-telemetry` left for later: server spec § 13) | `docs/adr/0016-observability.md`, server spec § 13 | `crates/manthan-backends/src/pool.rs:208-220,328-393`; `crates/manthan-gateway/src/v1.rs:757`; `crates/manthan-backends/src/tool_calls.rs:270,454` |
| 215 | Done (real-GPU runs on RunPod RTX 4090 pods on 2026-12-25 and 2026-12-26) | none | `docs/phases/reports/PHASE-3-evidence/gpu-load-test-2026-12-25.md`, `gpu-workers-2026-12-26.md` |
| 221 | Done (recorded in server spec § 7) | server spec § 7 | `crates/manthan-router/src/router.rs:51-62` |
| 222 | Done (in config.md capabilities) | none | `docs/specs/config.md:267`; `web/admin/src/lib/validate.ts:37` |
| 223 | Accepted (left for later and needs a decision, with row 196: server spec § 13) | server spec § 13 | `crates/manthan-backends/src/body.rs:173-183` |
| 225 | Done (api.md `/readyz` text) | `docs/specs/api.md` § `GET /readyz` | `crates/manthan-gateway/src/health.rs:93-119` |
| 265 | Done (rule added to db-schema.md § Migration policy) | `docs/specs/db-schema.md` § Migration policy | `docs/site/src/content/docs/deploy/upgrades-and-backups.md:49` |
| 266 | Done (the user allowed it for testing on 2026-12-27; serving stays native; CLAUDE.md wording left to the coordinator) | none | `docs/phases/PHASE-3-status.md` § Pending until the end |

## Counts

85 rows triaged (row 31 reported separately): Done 55, Accepted 29, Open 1 (183).
