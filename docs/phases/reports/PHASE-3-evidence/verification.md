# Phase 3 verification (2026-12-26)

Checked on `main` at `5fa7363`, in the worktree `.worktrees/p3-verify`. Every verdict below comes
from the code, the tests I ran and the files named. The status file and the reports were not taken
as proof; the GPU runs and the compose and kind runs could not be repeated here, so for those the
evidence files are cited and marked "evidence file".

## Summary

54 checklist items: **46 done, 6 partly done, 0 not done, 2 wait for the user.**

| Workstream | Done | Partly | Not done | Waits for the user |
|---|---|---|---|---|
| 3.0 Contract | 5 | 0 | 0 | 0 |
| 3.A Login methods | 7 | 1 | 0 | 0 |
| 3.B Orgs, roles, plans, quotas | 5 | 0 | 0 | 0 |
| 3.C GPU engines and routing | 5 | 0 | 0 | 0 |
| 3.D Cluster mode | 3 | 1 | 0 | 0 |
| 3.E Packaging | 4 | 0 | 0 | 1 |
| 3.F Web chat | 6 | 2 | 0 | 0 |
| 3.G Extra APIs | 4 | 0 | 0 | 0 |
| 3.H Client libraries | 5 | 0 | 0 | 0 |
| 3.L Launch readiness | 2 | 2 | 0 | 1 |

The gaps that matter most:
1. **Abuse reports and the moderation hook are not built** (3.L). The routes `POST /v1/reports`,
   `GET /admin/reports` and `POST /admin/reports/{report_id}/resolve` answer 403/501 from
   `crates/manthan-gateway/src/planned.rs` lines 24–38. Nothing reads `abuse.moderation.enabled`
   or `abuse.reports.per_day`. The security review calls this a blocker for open sign-up.
2. **Web chat tools `run_code` and MCP connectors**: built since this check (requests 340–349).
   `run_code` runs in a throwaway container (`crates/manthan-tools/src/code_runner.rs`, image
   `deploy/docker/sandbox`); connectors are an admin registry with sealed tokens
   (`crates/manthan-gateway/src/connectors.rs`, `chat/mcp.rs`). Left open: OAuth
   authorization code for connectors, and Allow once reaching another replica.
3. **SAML 2.0 is not built** (3.A). No XML-signature library passes `cargo deny`
   (`crates/manthan-auth/src/signin.rs` lines 127–129).
4. **Per-key and per-plan concurrency is counted per replica** (3.D). With N replicas the real
   limit is N times the setting (`crates/manthan-router/src/queue.rs` line 451, `try_enqueue`).
   "Stop" on a chat answer also only works on the replica writing it
   (`crates/manthan-gateway/src/chat/mod.rs` line 53).
5. **There is no console page for the web chat's per-plan settings** (3.F). Admins set them as
   flag rules on the Flags page.
6. **The web chat has few automated UI tests.** `web/chat` has 18 unit tests (9 files) and no
   component tests for the composer, sidebar, settings, voice or layouts. The admin console has
   292.

## Commands run

| Command | Result |
|---|---|
| `df -h /` | 21 GiB free, so I used my own `CARGO_TARGET_DIR=.worktrees/.target-verify` |
| `just check` (`CARGO_BUILD_JOBS=8 CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0`) | exit 0: fmt-check, clippy `-D warnings` clean; `cargo test --workspace` 1,544 passed, 0 failed, 4 ignored (all four are by-hand measurements); `cargo deny check`: advisories, bans, licences, sources ok; `scripts/test-tooling.sh` ok; Python client unit tests 24 OK; TypeScript client unit tests 22 pass |
| `cd web/admin && npm ci && npm run ci` | exit 0: 41 files, 292 tests passed; build has no inline scripts or outside origins; licences allowed (186 packages) |
| `cd web/chat && npm ci --ignore-scripts && npm run ci` | exit 0: 9 files, 18 tests passed; build clean; licences allowed (141 packages) |
| `cd docs/site && npm ci && npm run ci` | exit 0: 14,531 links on 103 pages and 19 console links resolve; licences allowed (385 packages, build-time exceptions BlueOak-1.0.0 and CC0-1.0) |
| `cd sdk/clients/typescript && npm ci --ignore-scripts && npm run ci` | exit 0: 22 tests passed; no runtime dependencies |
| `just deploy-check` | exit 0: both Dockerfiles pass `buildx --check`, bake plan prints, compose config valid for cpu, gpu and tunnel profiles, `helm lint --strict` and `helm template` pass for all three CI value files |
| `cargo test -p manthan-db --features pg-tests` against a throwaway PostgreSQL 16.15 (initdb in the scratch folder, port 54664, stopped and deleted after) | 352 passed, 1 ignored. The shared suite ran on every engine: 59 tests each on memory, SQLite in memory, SQLite file and Postgres; concurrency 11 each; web chat 4 each; uploads, engines, leases, tables on each |
| `cargo test -p manthan-cluster --features valkey-tests` (same Postgres; tests start their own `valkey-server`) | 18 passed |
| `cargo test -p manthan-server --features cluster-tests --test cluster` | 1 passed: `two_replicas_share_sessions_keys_limits_flags_and_jobs` |
| `shasum -a 256 -c crates/migrations.sha256` | all 12 files OK |
| Read-only GETs on the live server at `127.0.0.1:8080` | `/readyz` 200 ready, `/healthz` 200, `/v1/models` without auth 401 `missing_credentials`, `/docs/` 200 HTML, `/chat/` 200 HTML, `/ui/` 200 HTML, `/auth/providers` 200 (password only), `/public/status` 403 `feature_disabled` |

## 3.0 Contract

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Schema for orgs, teams, memberships, roles, plan quotas, identity links, passkeys, TOTP, recovery codes, conversations, messages, projects, files, share links; SQLite and Postgres; checksums | Done | `crates/manthan-db/migrations/0004_orgs_identity_chat.sql` (one portable file for both engines, header lines 1–9), later 0005, 0007–0012; all in `crates/migrations.sha256`, `shasum -c` OK; `tests::tables::postgres` and `tests::tables::sqlite_file` pass | No 0006 (none was needed, request 151) |
| Traits with in-memory fakes | Done | `IdentityProvider` `crates/manthan-auth/src/identity.rs:100` (fake `testing.rs:862`); `OrgRepo` `manthan-db/src/tenancy.rs:179`; `ConversationRepo` `chat.rs:216`; `FileStore` `files.rs:106` (local, S3, memory); `RateLimitStore` `manthan-router/src/router.rs:112` (memory, Valkey); `FlagChangeFeed` `manthan-flags/src/change_feed.rs:29` (local, Valkey); `LeaderElection` `manthan-db/src/cluster.rs:40` (single node, SQL lease, memory); `WebSearchProvider` `manthan-tools/src/web_search.rs:61` (SearXNG, fake) | |
| Protocol types and OpenAPI entries for every new route | Done | `crates/manthan-gateway/src/openapi.rs` `ENDPOINTS` from line 70 lists every Phase 3 route; `sdk/clients/openapi.json` checked by `snapshots_and_generated_code_are_current` (pass) | |
| Flags for every item, off by default | Done | `crates/manthan-flags/src/catalogue.rs` lines 1585–2389: every Phase 3 flag defaults to off or empty, except `api.think_tag_split` (2341) and `usage.rejections.aggregate` (2389), both on with a recorded reason (requests 220 and the fixes merge) | |
| Spec `docs/specs/server-v1.md` and ADRs | Done | `docs/specs/server-v1.md` (438 lines); `docs/adr/0020-organisations-tenancy.md`, `docs/adr/0021-identity-providers.md` | |

## 3.A Login methods

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| TOTP with recovery codes; org can require it | Done | `crates/manthan-auth/src/totp.rs` (RFC vectors test); tests `an_authenticator_app_becomes_the_second_step`, `a_required_second_step_is_set_up_during_sign_in` (org `require_mfa` at line 245) in `service/tests/signin.rs`; flags `auth.mfa.*` (1729–1765); docs `admin/two-step-sign-in.md` | |
| Passkeys: register, sign in, remove; re-register after a `public_url` change | Done | `passkeys_register_sign_in_and_go_stale_with_the_host` (`signin.rs:254`); console marks old ones (`web/admin/src/features/account/Security.tsx` lines 213–242); flag `auth.providers.passkey.enabled`; docs `admin/passkeys.md` | `doctor` does not list outdated passkeys (request 157) |
| Magic link and email code | Done | `email_links_and_codes_sign_in_and_tell_nothing` (`signin.rs:361`); flags `auth.providers.magic_link.enabled`, `email_code.*`, `email_login.*`; docs `admin/email-sign-in.md` | |
| Social: Google, GitHub, Microsoft, Apple, GitLab, each with its own client id and secret, tested against a fake | Done | Presets in `crates/manthan-auth/src/oidc.rs` lines 290–363; GitHub `oidc.rs:792`; tests `oidc_signs_in_with_pkce_nonce_and_a_checked_id_token`, `github_signs_in_with_the_primary_verified_address_and_orgs` (`crates/manthan-auth/tests/providers.rs`), `apple_client_secrets_are_es256_jwts` (`oidc.rs:988`), `a_form_post_callback_reaches_the_handler_and_redirects_to_the_ui`; admin editor `web/admin/src/features/settings/IdentityProviders.tsx`; guides `admin/providers/{google,github,microsoft,apple,gitlab}.md` | The fake sign-in runs only with the generic flavour and GitHub. Apple's name-from-form-post and Microsoft's tenant issuer are not run end to end. No manual run with real accounts yet (exit criterion 1, user) |
| Any OIDC provider, tested against a local fake | Done | `OidcProvider` `oidc.rs:580`; the providers test above runs a local fake issuer; guide `admin/providers/oidc.md` (Keycloak, Zitadel, Authentik) | |
| SAML 2.0 and LDAP/AD, JIT accounts, group → role mapping | Partly done | LDAP: `ldap.rs:192`, tests `ldap_binds_searches_and_binds_as_the_user`, `ldap_checks_the_directory_password`; JIT and groups: `external_sign_in_links_makes_accounts_and_maps_groups` (`signin.rs:459`); flag `auth.sso.jit_provisioning` | **SAML not built**: `signin.rs:127` answers "not available", metadata route planned (`planned.rs` line 27); `admin/providers/saml.md` explains the OIDC alternative (request 155) |
| Account linking by verified email; each method on/off by flag; admin screens and sign-in buttons | Done | flag `auth.account_linking.by_verified_email` (1717); linking in the JIT test above; `web/admin/src/features/settings/SignInMethods.tsx`, `IdentityProviders.tsx`, `features/auth/SignIn.tsx`; test `signin-methods.test.tsx`; `admins_manage_providers_and_config_rows_stay_read_only` | Linking a provider from the account page while signed in is deferred (request 157) |
| Docs page for each method with set-up steps | Done | `docs/site/src/content/docs/admin/providers/*.md` each with "At the provider", "In Manthan", "Test it"; `ldap.md`, `oidc.md`, `email-sign-in.md`, `passkeys.md`, `two-step-sign-in.md` | |

## 3.B Orgs, roles, plans, quotas

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Orgs, teams, memberships; roles owner, admin, member, viewer; scopes per API key | Done | `/v1/orgs/*` routes in `openapi.rs`; `roles_limit_what_members_may_do`, `org_key`, `a_removed_member_loses_every_org_route_and_key_at_once` (`crates/manthan-gateway/tests/gateway/orgs.rs`); `ApiKeyScope` `crates/manthan-protocol/src/manthan/common.rs:131`; docs `admin/organisations.md` | Organisations have no console screen; admins use the API (`organisations.md` line 37) |
| Plan quotas and org budgets with alerts | Done | router tests `rpm_limit_returns_rate_limit_exceeded`, `the_daily_budget_is_never_overrun`, etc. (`crates/manthan-router/tests/router/admission.rs`); `monthly_quotas_follow_their_flag`, `budgets_refuse_and_alert_once` (`orgs.rs:651,719`); flags `plans.monthly_quota.enabled`, `orgs.budgets.enabled` | A budget alert is only an audit entry and a log line; no email (`admin/plans-and-quotas.md` lines 69–72) |
| Two orgs fully isolated | Done | `one_org_never_reads_or_changes_another` (`orgs.rs:284`) loops over every org route in both directions; `a_token_sees_only_its_own_org` (SCIM); chat and files: `org_chats_belong_to_the_org_and_admins_can_read_them`, `someone_who_left_cannot_reach_the_org_chats`, `org_files_follow_the_same_rules` (`gateway/chat.rs`) | |
| SCIM 2.0 users and groups | Done | `/scim/v2/*` routes; tests `okta_provisions_finds_and_deactivates_a_user`, `entra_provisions_patches_and_deletes_a_user`, `groups_become_teams_with_okta_and_entra_member_patches` (`gateway/scim.rs`); flag `orgs.scim.enabled`; guides `admin/scim-okta.md`, `admin/scim-entra.md` | |
| Usage dashboards per user, team and model | Done | `web/admin/src/features/usage/Usage.tsx` lines 48–56, 299 (by org and team behind `features.usage_dashboards`); `usage.page.test.tsx`; `org_usage_is_grouped_by_team_and_admin_usage_by_org` | |

## 3.C GPU engines and routing

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| vLLM and SGLang (sidecar or remote), worker registration and heartbeats | Done | sidecars `crates/manthan-backends/src/sidecar_manager.rs` lines 310–317, 665–676; `/internal/workers/*`; `workers_register_beat_show_up_and_can_be_removed` (`gateway/engines.rs:39`), `silent_workers_drop_out_of_routing`; flags `ops.workers.*`; console `web/admin/src/features/ai-models/Workers.tsx`; guides `admin/gpu-worker.md`, `gpu-runpod.md`, `gpu-sglang.md` | |
| Tool-call normalisation (Hermes, Qwen, Llama, Mistral); JSON-schema output | Done | `each_tool_call_format_becomes_openai_tool_calls`, `streamed_tool_calls_are_normalised_while_text_streams`, `json_schema_output_is_passed_to_the_engine` (`crates/manthan-backends/tests/engines.rs`); `tool_calls_written_as_text_become_tool_calls` (gateway); flag `api.tool_call_normalisation` | |
| Prefix-cache routing, KV admission, LoRA, aliases and fallback chains | Done | `prefix_affinity_keeps_a_conversation_on_one_worker`, `kv_admission_skips_full_workers_and_refuses_when_all_are_full`, `lora_adapters_go_to_the_workers_that_have_them`, `a_failing_worker_falls_back_to_the_next_only_when_enabled` (`backends/tests/engines.rs` 438–572); `a_failing_model_falls_back_before_streaming`; flags `routing.*`; docs `admin/routing.md` | |
| `/v1/responses` and `/v1/messages` | Done | `responses_store_continue_and_belong_to_their_owner`, `responses_stream_events_and_function_calls`, `messages_round_trip_with_x_api_key_and_anthropic_errors`, `messages_stream_tool_use_blocks`; flags `features.responses_api`, `features.anthropic_messages`; docs `connect/responses.md`, `connect/anthropic-messages.md` | |
| Tests against recorded engine responses; 50-stream load test on a GPU | Done | 13 fixtures in `crates/manthan-backends/tests/fixtures/engines/`; evidence files `gpu-load-test-2026-12-25.md` (50 streams, 100 %) and `gpu-workers-2026-12-26.md` (two RTX 4090 workers, 1,865/1,865, p95 8.4 s) | Not repeated here (needs a GPU). Most fixtures are written in the engines' shapes, not captured. No latency target was agreed beforehand, so "within targets" cannot be checked |

## 3.D Cluster mode

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Postgres for every repo; whole db suite on both | Done | pg-tests run above: 352 passed, the shared suite on all four engines | |
| Valkey for rate limits, session cache, flag pub/sub | Done | `crates/manthan-cluster/src/lib.rs` lines 1–11 (own RESP2 client, request 200); 18 Valkey tests passed, including `revocations_throttles_and_flag_changes_reach_the_other_replica`, `an_outage_fails_closed_or_open_as_configured`; guide `admin/valkey.md` | |
| Stateless gateway: two replicas pass the same tests; leader election | Partly done | `two_replicas_share_sessions_keys_limits_flags_and_jobs` passed; leader jobs in `crates/manthan-server/src/cluster.rs` lines 118–190; guide `admin/several-servers.md` | Concurrency per key and per plan is per process (request 202); chat "stop" works only on the writing replica (192); refresh-retry window per process (208); `GET /admin/cluster` is still a 501 placeholder (`planned.rs` line 30) |
| Backup and restore runbook, tried once | Done | `docs/site/src/content/docs/admin/backups.md` lines 127–131 record the trial (pg_dump, tar, pg_restore, `doctor`, sign-in, file byte-equal) | No separate evidence file with the commands' output; not repeated here |

## 3.E Packaging

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Multi-arch images (CPU; CUDA/ROCm workers), SBOM, cosign | Done (set up) | `deploy/docker/docker-bake.hcl` line 14 (`linux/amd64,linux/arm64`); `Dockerfile`, `worker.Dockerfile`; `.github/workflows/images.yml` lines 99, 103–112, 165–175 (SBOM, provenance, keyless cosign on tags); `just deploy-check` passed | Only the arm64 server image was built (evidence `compose-run.md`); amd64 and the CUDA/ROCm worker images were linted, not built; the SBOM and signing path has never run |
| Compose stack tried on this Mac | Done | `deploy/compose/compose.yaml`; compose config valid in `deploy-check`; evidence file `compose-run.md` | |
| Helm chart with autoscaling, GPU workers, KEDA, CloudNativePG, cert-manager, external-dns, dashboards; lint and kind | Done | templates hold HPA, PDB, worker StatefulSet, ScaledObject, CNPG Cluster, Certificate, external-dns annotations (`ingress.yaml` lines 15–22), ServiceMonitor, `dashboards/`; lint passed here; evidence file `helm-kind-run.md` | |
| Cloudflare Tunnel option | Done | `deploy/helm/manthan/templates/cloudflared.yaml`, compose `tunnel` profile (config valid); guide `deploy/cloudflare-tunnel.md` | |
| Publishing images | Waits for the user | workflow stops before pushing without `IMAGE_REGISTRY` (`images.yml` lines 9–11) | No step-by-step registry guide in the docs site (see cross-cutting) |

## 3.F Web chat

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| React + Vite + TanStack, embedded, behind `features.web_chat_ui`, themed | Done | `crates/manthan-gateway/src/chat_ui.rs` lines 1, 16, 46 (`rust_embed`); `the_chat_page_is_served_only_while_its_flag_is_on`, `the_chat_settings_theme_is_the_account_theme`; live `/chat/` 200 | |
| Conversations in the database, model picker, streaming, markdown and code, history, settings | Done | migration 0009; `a_chat_is_made_answered_renamed_and_deleted`, `answers_stream_as_server_sent_events`; web tests `markdown.test.ts`, `stream.test.ts`; `web/chat/src/chat/ModelPicker.tsx` | |
| Projects, search, pin/rename/archive/delete/export, edit and regenerate with branches, stop | Done | `projects_hold_chats_and_instructions`, `export_settings_memory_and_search`, `edits_and_regenerations_make_branches`; stop route `chat/answer.rs:301` | No test that "stop" ends a running stream (only its access check, `chat.rs:787`); archive has no test |
| Custom instructions, artifacts, slash commands, quota meter | Done | `artifacts_keep_versions`, custom instructions in `export_settings_memory_and_search`; `web/chat/src/chat/commands.ts` (+ `commands.test.ts`); quota meter `Sidebar.tsx:166` | Slash commands and the quota meter are client-side flags only |
| Tools: web search, fetch page, run code, MCP | Done | `web_search_runs_through_the_provider` (`chat.rs:514`), `fetch_page_refuses_local_addresses` (`chat/tools.rs`), `tests/gateway/chat_tools.rs` (6 tests: run code with a fake runner, busy and unavailable, connector registry with sealed tokens, address guard, read-only and confirmed connector calls), `code_runner::real_container_runs_and_is_locked_down` (opt-in, real Docker); guides `admin/web-search-searxng.md`, `admin/run-code.md`, `admin/mcp-connectors.md` | OAuth authorization code for connectors not built; Allow once is not forwarded between replicas (requests 340–349) |
| Memory (off by default), voice (server or browser), share links (org and public) | Done | memory on and off in `export_settings_memory_and_search` (line 398); `public_links_show_the_chat_up_to_the_link_only` (public flag off and on, 454–457), org shares in the org tests; voice in `web/chat/src/chat/Composer.tsx` lines 35–128 | Voice has no automated test in either mode |
| Admin: per-plan chat features, `chat.retention`, prompt-logging notice | Partly done | per-plan through flag rules (`admin/web-chat.md` lines 33–68); retention job `crates/manthan-server/src/cluster.rs:175`, test `the_retention_sweep_deletes_old_chats_only_when_set`; notice `Sidebar.tsx:144` | No console page for the chat settings (request 197) |
| Phone and desktop layouts; docs pages | Done | `web/chat/src/index.css` lines 1422 and 1485 (820 px breakpoint); docs `chat/index.md`, `projects.md`, `sharing.md`, `tools.md`, `voice-and-memory.md`, `admin/web-chat.md` | Layouts are not checked by any test |

## 3.G Extra APIs

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Rerank | Done | `rerank_sorts_cuts_and_records_usage` (`gateway/extra.rs:90`); flag `features.rerank`; docs `connect/rerank.md`, `admin/rerank-models.md` | |
| Image input on chat | Done | `image_urls_are_fetched_once_and_checked` (`extra.rs:508`); flags `features.vision`, `features.vision_remote_urls`; docs `connect/images.md`, `admin/vision-models.md` | |
| Audio transcription with whisper.cpp | Done | `transcriptions_take_a_form_and_answer_in_each_format` (`extra.rs:151`); sidecar in `sidecar_manager.rs`; flag `features.audio_transcriptions`; guide `admin/transcription.md` | Separate `whisper` backend kind waits for a decision (request 173) |
| Files API | Done | `files_are_private_listed_downloaded_and_deleted`, `expired_files_are_hidden_then_swept`; S3 store tests in `manthan-cluster`; flags `features.files`, `files.*`; docs `connect/files.md`, `admin/file-storage.md` | |

## 3.H Client libraries

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Python, TypeScript, then Rust, generated plus a thin layer | Done | `sdk/clients/python/src/manthan/_generated.py`, `sdk/clients/typescript/src`, `sdk/clients/rust` | |
| OpenAI-shaped calls; keys, usage, admin, flags, catalog | Done | `_resources.py`; docs `clients/*.md` | |
| Streaming, retries, typed errors, timeouts, no telemetry | Done | `_errors.py` lines 33–136, `_transport.py` lines 16–93; TS unit tests "retries", "timeouts", "streaming" pass; TS has no runtime dependencies | |
| Suites against a real server; drift check in CI | Done | drift: `snapshots_and_generated_code_are_current` (`sdk/clients/rust/tests/generated.rs:74`) runs in `cargo test`, which CI runs; live suites `sdk/clients/tests/live.py`, `python/tests/test_live.py` (18 tests) | Live suites not re-run here (they need a signed-in key on a real server). Python and TypeScript unit tests are not a CI job (request 182) |
| Docs with examples; name check; publishing waits | Done | `docs/site/src/content/docs/clients/{index,python,typescript,rust}.md`; names checked in request 185 | Publishing waits for the user |

## 3.L Launch readiness

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Terms, privacy, acceptable use, drafted for review | Waits for the user | `docs/legal/terms-of-service.md`, `privacy-policy.md`, `acceptable-use-policy.md`; `docs/legal/README.md` says not published, placeholders listed | User and lawyer review |
| Abuse controls: CAPTCHA, sign-up limits, per-plan caps, report and ban tools, moderation hook | Partly done | evidence file `abuse-controls.md`; CAPTCHA `crates/manthan-auth/src/captcha.rs`; `external_sign_up_counts_toward_the_per_ip_limit`; disable user via `PATCH /admin/users/{user_id}` | **Reports and moderation not built** (`planned.rs` lines 31–36; requests 230, 231); no command-line ban tools (232) |
| Status page, uptime alerts, incident runbook | Partly done | `admin/uptime-and-status.md` (outside check, metric alerts, outside status page), `admin/incidents.md` (nine runbooks) | Built-in `/public/status` is a placeholder (live server: 403; request 238). The outside monitor and status page need the user's accounts |
| Model licence review | Done | evidence file `model-licences.md`; docs `admin/model-licences.md` | |
| Security review against the threat model | Done | evidence file `security-review.md`: 0 high, 3 medium open (S-2, S-4, S-6), 5 low; S-1 fixed with a test; all 87 Phase 1 threats still have their test | The open mediums are requests 230/231, 235 and 237 |

## Cross-cutting rules

| Rule | Result | Evidence |
|---|---|---|
| Every new behaviour behind a flag | Holds, with two recorded exceptions on by default (`api.think_tag_split`, `usage.rejections.aggregate`). Cluster mode, GPU engines and files storage are config, not flags, as the spec says | catalogue lines 1585–2389 |
| Every flag documented | Holds. All 202 catalogue keys are in `docs/specs/flags.md` and in the generated `docs/site/.../reference/flags.md` (`models.<name>.*` HTML-escaped there); `docs_reference_is_current` passes | script over `catalogue.rs` |
| Flags read by code | `abuse.reports.per_day` and `abuse.moderation.enabled` are read by nothing (known, 3.L). `chat.slash_commands.enabled`, `chat.quota_meter.enabled`, `chat.voice.mode`, `features.usage_dashboards` are read by the web apps only, not enforced by the server (UI features, acceptable) | grep |
| Every user or admin feature has a docs page | Holds | 103 pages build and link-check |
| Set-up guide for each feature needing an account or key | Holds for social and company sign-in, LDAP, SCIM, email, SearXNG, GPU engines, Valkey, Postgres, S3 storage, Cloudflare Tunnel. **Missing:** an image registry guide (only one line in `deploy/docker.md` line 22 and `deploy/docker/README.md` line 23; nothing on the token, the `IMAGE_REGISTRY` variable or checking a cosign signature). The Turnstile steps (`admin/sign-in.md` lines 51–59) have no "check it works" step | file headings |
| Migrations have checksums | Holds: 12 of 12 OK; no applied file changed | `shasum -c` |
| No plan labels in code, comments, user-facing strings | No Phase 3 labels found in `crates/`, `web/`, `sdk/`, `deploy/`, `docs/site/src`. Older labels remain: `docs/site/.../reference/settings.md` line 26 (user-facing "request 77", generated from `docs/specs/config.md` line 57, which the docs generator's filter misses); `crates/manthan-server/src/doctor/local.rs` line 428 ("GAP-28" in a `doctor` hint shown to users); "workstream 2.x"/"request N"/"Phase 4" in crate READMEs (`manthan-cli`, `-store`, `-tools`, `-permissions`, `-providers`, `-agent-core`, `-agent-protocol`); `web/admin/src/lib/api/types.ts` line 1 ("Phase 1"); a test name in `web/admin/src/features/auth/auth.test.tsx` line 109 ("request 10") | grep |
| Permissive licences only | Holds: `cargo deny check` ok; npm licence checks pass in all four web packages (build-time exceptions recorded in requests 121 and 129) | runs above |
| Request log | 40-odd Phase 3 rows (140–266) are still `Open`, many only "for review"; the coordinator has not closed them | `docs/phases/requests.md` |

## Gaps worth fixing before the report

| Gap | Size |
|---|---|
| Abuse reports: build `POST /v1/reports`, admin list and resolve, a console page (request 230). The security review calls it a blocker for open sign-up | medium |
| Moderation hook behind `abuse.moderation.enabled` (request 231), or decide to drop it from the checklist | medium |
| Count per-key and per-plan concurrency in Valkey in cluster mode (request 202); the store side exists | medium |
| Web chat UI tests: component tests for the composer (voice off/server/browser, slash commands, uploads), sidebar (quota meter, logging notice), settings and the phone layout; a gateway test that "stop" ends a running stream | medium |
| Console page for the chat's per-plan settings (request 197) | medium |
| Console screens for organisations, teams, members and SCIM tokens (API only today) | medium |
| Image registry set-up guide: create the registry and token, set `IMAGE_REGISTRY`, run a tag build, check the cosign signature | small |
| Remove the leftover plan labels listed above, and make the docs generator drop "; request N)" | small |
| Add Python/TypeScript client unit tests, `just deploy-check` and the cluster suite as CI jobs (requests 182, 260, 203) | small |
| Fake-provider sign-in runs for the Apple (form post with name) and Microsoft (tenant issuer) paths | small |
| Update the `auth.signup.per_ip_limit` description and regenerate the reference (request 239) | small |
| Budget alert by email, not only the audit log | small |
| ~~`run_code` sandbox and MCP connectors (request 194)~~ built (requests 340–349) | done |
| SAML: waits for an XML-signature library that passes `cargo deny` (request 155); decide to move it out of Phase 3 | large (blocked) |

Waiting for the user, not counted as gaps: publishing images and client packages, legal review,
real provider accounts and one manual sign-in per method, the outside uptime monitor and status
page, and a real-GPU repeat if wanted.
