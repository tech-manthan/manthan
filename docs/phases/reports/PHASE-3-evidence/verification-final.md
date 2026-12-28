# Phase 3 verification, final (2026-12-29)

Checked on `main` at `ed7b0e2` ("docs: Phase 3 status, every open request closed"), in the worktree
`.worktrees/p3-report`. This replaces the verdicts of [`verification.md`](verification.md)
(2026-12-26, at `5fa7363`): every item was checked again against the current code, its tests and
its docs page. The status file was not taken as proof. The GPU runs, the compose run and the kind
run cannot be repeated on this Mac, so for those the evidence file is cited and marked
"evidence file". The PostgreSQL suites were not re-run here: this check does not start or touch any
PostgreSQL. They run as the `postgres` and `cluster` jobs in CI (`.github/workflows/ci.yml` lines
102 and 133) and were run at each merge.

## Summary

54 checklist items: **51 done, 1 partly done, 2 wait for the user.** (2026-12-26: 46, 6, 2.)

| Workstream | Done | Partly | Waits for the user |
|---|---|---|---|
| 3.0 Contract | 5 | 0 | 0 |
| 3.A Login methods | 7 | 1 | 0 |
| 3.B Orgs, roles, plans, quotas | 5 | 0 | 0 |
| 3.C GPU engines and routing | 5 | 0 | 0 |
| 3.D Cluster mode | 4 | 0 | 0 |
| 3.E Packaging | 4 | 0 | 1 |
| 3.F Web chat | 8 | 0 | 0 |
| 3.G Extra APIs | 4 | 0 | 0 |
| 3.H Client libraries | 5 | 0 | 0 |
| 3.L Launch readiness | 4 | 0 | 1 |

The one item partly done is SAML 2.0 (3.A): it is not built, because no XML-signature library
passes `cargo deny`. The user will decide on it at the end of the work.

All six gaps of 2026-12-26 are closed: abuse reports and the moderation hook, `run_code` and MCP
connectors, concurrency and chat stop across replicas, the console page for the chat's per-plan
settings, the console pages for organisations, and the web chat's UI tests (18 then, 208 now).

## Commands run

| Command | Result |
|---|---|
| `just check` (`CARGO_BUILD_JOBS=8 CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0`, shared target dir) | exit 0. `cargo fmt --check` clean; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace`: **1,626 passed, 0 failed, 5 ignored** in 102 test binaries (the five ignored are by-hand measurements or run by another test); `cargo deny check`: advisories ok, bans ok, licenses ok, sources ok; `scripts/test-tooling.sh`: tooling checks passed; Python client unit tests: 24 OK; TypeScript client unit tests: 22 pass |
| `cd web/admin && npm ci && npm run ci` | exit 0: source lint 111 files ok; **47 test files, 353 tests passed**; build has no inline scripts or styles and no outside origins; licences allowed (186 packages) |
| `cd web/chat && npm ci --ignore-scripts && npm run ci` | exit 0: source lint 46 files ok; **20 test files, 208 tests passed**; build clean; licences allowed (141 packages) |
| `cd docs/site && npm ci --ignore-scripts && npm run ci` | exit 0: 111 pages, no inline scripts or styles; **16,684 links on 111 pages and 25 console links resolve**; licences allowed (385 packages; build-time exceptions BlueOak-1.0.0 and CC0-1.0) |
| `cd sdk/clients/typescript && npm ci --ignore-scripts && npm run ci` | exit 0: 22 tests passed; build ok; no runtime dependencies (24 packages) |
| `just deploy-check` | exit 0: both Dockerfiles "Check complete, no warnings found"; bake plan prints; compose config valid for the cpu, gpu and tunnel profiles; `helm lint --strict` and `helm template` pass for the three CI value files; `deploy/monitoring/check.sh`: 34 alerts, 2 dashboards, Prometheus, rule and Alertmanager configs valid |
| `cargo test -p manthan-cluster --features valkey-tests` (tests start their own `valkey-server`; no PostgreSQL needed) | 20 passed, among them `counters_and_slots_are_shared`, `a_chat_stop_reaches_the_replica_writing_the_answer`, `stream_slots_have_the_configured_lease` |
| `cd crates && shasum -a 256 -c migrations.sha256` | all 14 files OK (0001–0005, 0007–0014, store 0001); no applied file changed |
| `curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8080/readyz` and `/public/info` (read only) | 200 and 200; `/readyz` body `{"status":"ready"}` |

## 3.0 Contract

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Schema for orgs, teams, memberships, roles, quotas, identity links, passkeys, TOTP, recovery codes, chats, messages, projects, files, share links; SQLite and Postgres; checksums | Done | `crates/manthan-db/migrations/0004_orgs_identity_chat.sql` and 0005, 0007–0014; `crates/migrations.sha256` (14 OK); shared db suite on memory and SQLite in `just check` | No 0006 (none needed, request 151) |
| Traits with in-memory fakes | Done | `IdentityProvider` `crates/manthan-auth/src/identity.rs`; `OrgRepo` `manthan-db/src/tenancy.rs`; `ConversationRepo` `chat.rs`; `FileStore` `files.rs`; `RateLimitStore` `manthan-router/src/router.rs` (memory, Valkey); `FlagChangeFeed` `manthan-flags/src/change_feed.rs`; `LeaderElection` `manthan-db/src/cluster.rs`; `WebSearchProvider` `manthan-tools/src/web_search.rs` | |
| Protocol types and OpenAPI entries for every new route | Done | `crates/manthan-gateway/src/openapi.rs` `ENDPOINTS` (also `/v1/reports`, `/admin/reports`, `/admin/cluster`, `/public/status`, `/v1/me/export`, `/v1/me/delete`); `snapshots_and_generated_code_are_current` passed | |
| Flags for every item, off by default | Done | `crates/manthan-flags/src/catalogue.rs`; `crates/manthan-flags/tests/registry.rs:103` (203 fixed flags, 5 templates); on by default only `api.think_tag_split` and `usage.rejections.aggregate`, both kept by the user (`7f4facc`) | |
| Spec `server-v1.md` and ADRs | Done | `docs/specs/server-v1.md`; `docs/adr/0020-organisations-tenancy.md`, `0021-identity-providers.md` | |

## 3.A Login methods

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| TOTP with recovery codes; org can require it | Done | `crates/manthan-auth/src/totp.rs`; `an_authenticator_app_becomes_the_second_step`, `a_required_second_step_is_set_up_during_sign_in`; docs `admin/two-step-sign-in.md` | |
| Passkeys; re-register after a `public_url` change | Done | `passkeys_register_sign_in_and_go_stale_with_the_host` (passed); console `web/admin/src/features/account/Security.tsx`; docs `admin/passkeys.md` | `doctor` does not list outdated passkeys (left for later, server spec § 13) |
| Magic link and email code | Done | `email_links_and_codes_sign_in_and_tell_nothing`; docs `admin/email-sign-in.md` | |
| Social: Google, GitHub, Microsoft, Apple, GitLab, against a fake | Done | `crates/manthan-auth/tests/providers.rs`: `oidc_signs_in_with_pkce_nonce_and_a_checked_id_token`, `github_signs_in_with_the_primary_verified_address_and_orgs`, `apple_signs_in_with_a_form_post_and_the_name_of_the_first_sign_in` (line 431), `microsoft_checks_the_tenant_issuer_single_and_multi_tenant` (line 519), all passed; guides `admin/providers/*.md` | No manual run with real accounts (exit criterion 1; the user registers the apps later) |
| Any OIDC provider, against a local fake | Done | `OidcProvider` in `crates/manthan-auth/src/oidc.rs`; guide `admin/providers/oidc.md` | |
| SAML 2.0 and LDAP/AD, JIT accounts, group → role mapping | **Partly done** | LDAP `crates/manthan-auth/src/ldap.rs`, `ldap_binds_searches_and_binds_as_the_user`; JIT and groups `external_sign_in_links_makes_accounts_and_maps_groups` | **SAML not built.** `crates/manthan-gateway/src/planned.rs` lines 23–27: `/auth/saml/{provider}/metadata` is the only planned route left (403/501). Waits for an XML-signature library that passes `cargo deny` (request 155); a user decision at the end of the work |
| Account linking by verified email; flags; admin screens and sign-in buttons | Done | flag `auth.account_linking.by_verified_email`; `web/admin/src/features/settings/SignInMethods.tsx`, `IdentityProviders.tsx` (with the warning for providers that trust email, request 237), `features/auth/SignIn.tsx` | Linking from the account page while signed in is left for later (§ 13) |
| Docs page for each method | Done | `docs/site/src/content/docs/admin/providers/*.md`, `ldap.md`, `oidc.md`, `email-sign-in.md`, `passkeys.md`, `two-step-sign-in.md`; link check passed | |

## 3.B Orgs, roles, plans, quotas

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Orgs, teams, memberships, roles, scopes per key | Done | `crates/manthan-gateway/tests/gateway/orgs.rs` (`roles_limit_what_members_may_do`, `a_removed_member_loses_every_org_route_and_key_at_once`); console `web/admin/src/features/orgs/` (`Orgs.tsx`, `Members.tsx`, `Teams.tsx`, `Scim.tsx`, `OrgSettings.tsx`, `orgs.page.test.tsx`) | |
| Plan quotas; org budgets and alerts | Done | `crates/manthan-router/tests/router/admission.rs`; `monthly_quotas_follow_their_flag`, `budgets_refuse_and_alert_once`; alert email behind `orgs.budgets.alert_email` (`catalogue.rs:1861`) | |
| Two orgs isolated | Done | `one_org_never_reads_or_changes_another` (passed); chat and files org tests in `gateway/chat.rs` | |
| SCIM 2.0 | Done | `gateway/scim.rs` (Okta and Entra users and groups); guides `admin/scim-okta.md`, `scim-entra.md` | |
| Usage dashboards | Done | `web/admin/src/features/usage/Usage.tsx`, `usage.page.test.tsx` | |

## 3.C GPU engines and routing

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| vLLM and SGLang, worker registration and heartbeats | Done | `crates/manthan-backends/src/sidecar_manager.rs`; `workers_register_beat_show_up_and_can_be_removed`, `silent_workers_drop_out_of_routing`, `worker_routes_answer_only_the_allowed_networks` (`gateway/engines.rs:769`); console `Workers.tsx`; guides `admin/gpu-worker.md`, `gpu-runpod.md`, `gpu-sglang.md`, `gpu-many-workers.md` | |
| Tool-call normalisation; JSON-schema output | Done | `crates/manthan-backends/tests/engines.rs` (`each_tool_call_format_becomes_openai_tool_calls`, `json_schema_output_is_passed_to_the_engine`) | |
| Prefix routing, KV admission, LoRA, aliases, fallback | Done | `backends/tests/engines.rs` routing tests; docs `admin/routing.md` | |
| `/v1/responses` and `/v1/messages` | Done | `responses_store_continue_and_belong_to_their_owner`, `messages_round_trip_with_x_api_key_and_anthropic_errors`; docs `connect/responses.md`, `connect/anthropic-messages.md` | |
| Recorded engine responses; 50-stream GPU load test | Done (evidence file) | fixtures `crates/manthan-backends/tests/fixtures/engines/`; evidence files [`gpu-load-test-2026-12-25.md`](gpu-load-test-2026-12-25.md) (one RTX 4090, 50 concurrent, 100 %) and [`gpu-workers-2026-12-26.md`](gpu-workers-2026-12-26.md) (two RTX 4090 workers, 128 concurrent, 1,865/1,865, p95 8.4 s, failover with no failed chat) | Not repeatable here. No latency target was agreed beforehand |

## 3.D Cluster mode

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Postgres for every repo; the db suite on both | Done | CI job `postgres` (`ci.yml:102`); `crates/manthan-db/src/tests/` runs the shared suite per engine; the live server runs on PostgreSQL 16 since 2026-12-27 | Not re-run here (no PostgreSQL started) |
| Valkey for rate limits, session cache, flag pub/sub | Done | `crates/manthan-cluster`; 20 Valkey tests passed here; guide `admin/valkey.md` | |
| Stateless gateway: two replicas pass the same tests; leader election | Done | `two_replicas_share_sessions_keys_limits_streams_stops_flags_and_jobs` (`crates/manthan-server/tests/cluster.rs:437`, CI job `cluster`); concurrency slots in Valkey (`counters_and_slots_are_shared`), chat stop across replicas (`a_chat_stop_reaches_the_replica_writing_the_answer`); `GET /admin/cluster` built (`app.rs:409`, `the_cluster_status_of_one_server_shows_this_replica`) | The refresh replay window stays per replica: load balancers must not retry `POST /auth/refresh` on another one (request 314). The worker sweep and response purge run on every replica, not under the lease (request 211). A chat tool's "Allow once" sent to another replica is not forwarded (request 349) |
| Backup and restore runbook, tried once | Done | `docs/site/src/content/docs/admin/backups.md` records the trial; `admin/sqlite-to-postgres.md` for the database copy | No separate evidence file with the output |

## 3.E Packaging

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Multi-arch images, SBOM, cosign set up | Done (set up) | `deploy/docker/docker-bake.hcl`, `Dockerfile`, `worker.Dockerfile`; `.github/workflows/images.yml`; `deploy-check` passed; guide `deploy/image-registry.md` | Only the arm64 server image was ever built; amd64 and the CUDA/ROCm worker images are linted, not built; the SBOM and signing path has never run (it runs on the first version tag) |
| Compose stack tried on this Mac | Done (evidence file) | `deploy/compose/compose.yaml`; config valid in `deploy-check`; evidence file [`compose-run.md`](compose-run.md) | Local image, not a published one |
| Helm chart; lint and kind | Done (evidence file) | `deploy/helm/manthan/`; lint and template passed here; evidence file [`helm-kind-run.md`](helm-kind-run.md) | Local image |
| Cloudflare Tunnel option | Done | `deploy/helm/manthan/templates/cloudflared.yaml`, compose `tunnel` profile; guide `deploy/cloudflare-tunnel.md` | |
| Publishing images | Waits for the user | `images.yml` stops before pushing without the registry variables; guide `deploy/image-registry.md` | Deferred by the user to the end of the work |

## 3.F Web chat

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| React + Vite + TanStack, embedded, behind `features.web_chat_ui`, themed | Done | `crates/manthan-gateway/src/chat_ui.rs`; `the_chat_page_is_served_only_while_its_flag_is_on`; `web/chat/src/app/theme.test.tsx` | |
| Conversations in the database, model picker, streaming, markdown, history, settings | Done | migration 0009; `a_chat_is_made_answered_renamed_and_deleted`, `answers_stream_as_server_sent_events`; `web/chat/src/pages/Settings.test.tsx` | |
| Projects, search, pin/rename/archive/delete/export, edit and regenerate, stop | Done | `projects_hold_chats_and_instructions`, `edits_and_regenerations_make_branches`, `stop_ends_an_answer_while_it_streams` (`gateway/chat.rs:1092`); `Sidebar.test.tsx` "archives a chat" (line 79) | |
| Custom instructions, artifacts, slash commands, quota meter | Done | `artifacts_keep_versions`; `web/chat/src/chat/commands.ts` and tests; quota meter and logging notice in `Sidebar.test.tsx` | Slash commands and the meter are client-side flags only |
| Tools: web search, fetch page, run code, MCP | Done | `web_search_runs_through_the_provider`; `fetch_page` range tests in `crates/manthan-gateway/src/chat/tools.rs` (request 234); `gateway/chat_tools.rs`: `run_code_runs_in_the_runner_behind_its_flag_and_is_audited`, `a_busy_runner_says_so_and_an_unavailable_one_too`, `admins_register_test_and_remove_connectors_with_sealed_tokens`, `connector_urls_on_this_machine_are_refused_without_the_allow_list`, `read_only_connector_tools_run_and_are_audited`, `other_connector_tools_wait_for_the_person`; `web/chat/src/chat/Tools.test.tsx`; guides `admin/run-code.md`, `admin/mcp-connectors.md`, `admin/web-search-searxng.md` | Connectors use client credentials only; OAuth sign-in per person and "Allow once" across replicas are left for later (request 349) |
| Memory, voice (server or browser), share links (org and public) | Done | memory on and off in `export_settings_memory_and_search`; `public_links_show_the_chat_up_to_the_link_only`; voice off, server and browser in `web/chat/src/chat/Composer.test.tsx` (lines 194, 263, 282, 289, 415) | |
| Admin: per-plan chat features, `chat.retention`, prompt-logging notice | Done | console `web/admin/src/features/settings/WebChat.tsx`, `webchat.page.test.tsx`; `the_retention_sweep_deletes_old_chats_only_when_set`; notice in `Sidebar.test.tsx` | `chat.retention` and the web-search settings are global and stay on the Flags page (request 197) |
| Phone and desktop layouts; docs pages | Done | phone tests in `web/chat/src/chat/ChatView.test.tsx` (lines 523, 535); docs `chat/*.md`, `admin/web-chat.md` | |

## 3.G Extra APIs

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Rerank | Done | `rerank_sorts_cuts_and_records_usage`; console capability picker offers it now (`837a6d0`) | |
| Image input on chat | Done | `image_urls_are_fetched_once_and_checked` | |
| Audio transcription with whisper.cpp | Done | `transcriptions_take_a_form_and_answer_in_each_format`; guide `admin/transcription.md` | Streaming transcriptions left for later (request 177); a separate `whisper` backend kind was not added (request 173, accepted) |
| Files API | Done | `files_are_private_listed_downloaded_and_deleted`, `expired_files_are_hidden_then_swept` | Using file ids inside chat messages left for later (request 177) |

## 3.H Client libraries

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Python, TypeScript, then Rust | Done | `sdk/clients/python`, `typescript`, `rust` | |
| OpenAI-shaped calls; Manthan parts | Done | `_resources.py`; docs `clients/*.md` | |
| Streaming, retries, typed errors, timeouts, no telemetry | Done | Python unit 24 OK and TypeScript 22 pass in `just check`; TypeScript has no runtime dependencies | |
| Suites against a real server; drift check in CI | Done | drift: `snapshots_and_generated_code_are_current` (passed); CI job `clients` (`ci.yml:190`); live suites passed at merge (Python 18/18, TypeScript 13/13, Rust 4/4, PHASE-3-status 3.H row) | Live suites not re-run here (they need a key on a real server) |
| Docs; name check; publishing waits | Done | `docs/site/src/content/docs/clients/*.md`; names checked (request 185) | Publishing deferred by the user |

## 3.L Launch readiness

| Item | Verdict | Evidence | Gap |
|---|---|---|---|
| Terms, privacy, acceptable use, drafted | Waits for the user | `docs/legal/terms-of-service.md`, `privacy-policy.md`, `acceptable-use-policy.md`; `docs/legal/README.md` | Review by the user (and a lawyer); not published |
| Abuse controls: CAPTCHA, sign-up limits, per-plan caps, report and ban tools, moderation hook | Done | CAPTCHA `crates/manthan-auth/src/captcha.rs`; reports `crates/manthan-gateway/src/reports.rs`, moderation `moderation.rs`, tests in `gateway/reports.rs` (`a_report_is_checked_capped_and_shown_to_admins_only`, `resolving_revokes_the_link_or_disables_the_person_and_is_audited`, `flagged_prompts_never_reach_the_model_and_are_recorded`, `an_unreachable_check_refuses_unless_it_fails_open`, `the_web_chat_checks_the_message_before_storing_it`); console `web/admin/src/features/people/Reports.tsx`; ban commands `admin disable-user`, `enable-user`, `sign-out`, `revoke-keys` (`crates/manthan-server/src/commands.rs:293`, test `admin_disable_enable_sign_out_and_revoke_keys_by_email`); docs `admin/abuse-reports.md`, `admin/moderation.md`; evidence file [`abuse-controls.md`](abuse-controls.md) | Turnstile is not on the live server (deferred by the user) |
| Status page, uptime alerts, incident runbook | Done | `/public/status` behind `ops.status_page.enabled` (`public_status_is_off_by_default_and_small_when_on` and three more); `deploy/monitoring/` and the chart's alert rules (`check.sh`: 34 alerts, 2 dashboards); metrics `manthan_login_failures_total`, `manthan_signups_total`, `manthan_captcha_checks_total`, `manthan_ready`, `manthan_build_info`, `manthan_worker_auth_failures_total`; docs `admin/uptime-and-status.md`, `admin/monitoring.md`, `admin/incidents.md` | Running the monitoring on this Mac is deferred by the user (needs an alert email address and an SMTP password) |
| Model licence review | Done (evidence file) | [`model-licences.md`](model-licences.md); docs `admin/model-licences.md` | |
| Security review against the threat model | Done (evidence file) | [`security-review.md`](security-review.md): 0 high, 3 medium, 5 low at the time; since fixed: S-2 (reports and moderation, requests 230–232), S-4 (worker network allow-list and wrong-token count, 235), S-5 (`doctor` warns on plain-HTTP workers, 236), S-6 (console warning, 237), S-7 (export and deletion, 233), S-8 (ban commands, 232), S-9 (worker-only models ready), S-10 (status page, 238) | The review file itself was not re-run after the fixes; a pen test by a person is still advised before open sign-up |

## Cross-cutting

| Rule | Result | Evidence |
|---|---|---|
| New behaviour behind a flag | Holds; new features since 2026-12-26 are off by default: `abuse.reports.enabled`, `abuse.moderation.enabled`, `features.account_export`, `features.account_delete`, `ops.status_page.enabled`, run code and connectors flags | catalogue; tests set each flag on |
| Every flag documented | Holds: `docs_reference_is_current` passed | `just check` |
| Docs page per feature; set-up guides | Holds: image registry guide added (`deploy/image-registry.md`), Turnstile steps (`cc9b738`), database copy (`admin/sqlite-to-postgres.md`) | link check |
| No plan labels in code or user-facing text | Holds: the only matches are the docs generator's own filter and its tests (`crates/manthan-server/src/docs_gen.rs` lines 86–911) | grep over `crates/`, `web/`, `sdk/`, `deploy/`, `docs/site/src/content` |
| Migrations checked | 14 of 14 OK | `shasum -c` |
| Permissive licences | Holds | `cargo deny`, the four npm licence checks |
| Request log | One row is still `Open`: 108 (a Phase 2 note to record what the permission engine built in `agent-interfaces.md`). The other 255 rows are Done, Accepted, Approved, Pre-approved or Rejected. Server spec § 13 still lists the console capability picker (request 174), which `837a6d0` built | `docs/phases/requests.md` line 106; `docs/specs/server-v1.md` § 13 |
