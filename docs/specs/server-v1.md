# Server v1 contract (Phase 3)

This is the binding contract of the Phase 3 workstreams (3.A–3.H). It fixes the data, traits,
routes, flags and behaviour they build against. The plan and checklist are in
[`docs/phases/PHASE-3-server-v1.md`](../phases/PHASE-3-server-v1.md) and
[`PHASE-3-status.md`](../phases/PHASE-3-status.md). The decisions behind it are
[ADR-0020](../adr/0020-organisations-tenancy.md) (organisations and tenancy) and
[ADR-0021](../adr/0021-identity-providers.md) (identity providers).

What the contract step delivered, and where:

| Part | Where |
|---|---|
| Schema | migrations `0004_orgs_identity_chat.sql`, `0005_usage_events_endpoints.sql`; [db-schema.md](db-schema.md) § Server v1 tables |
| Repository traits and fakes | `manthan-db`: `tenancy`, `identity`, `chat`, `files`, `cluster`, `reports`; fakes in `manthan_db::testing` (`MemoryAppDb`, `MemoryFileStore`, `MemoryLeader`) |
| Other traits | `manthan-auth::identity` (`IdentityProvider`, `IdentityProviders`, `SecretSealer`), `manthan-auth::org_authz` (role table), `manthan-router::RateLimitStore` (window counters, slots), `manthan-flags::FlagChangeFeed`, `manthan-tools::web_search::WebSearchProvider` |
| Wire types | `manthan-protocol`: `manthan::{signin, orgs, scim, chat, cluster, reports}`, `openai::{files, rerank, audio, responses}`, `anthropic` |
| Routes | [api.md](api.md) rows 93–203; `manthan-gateway::planned` answers them until each feature lands |
| Flags | [flags.md](flags.md) § Organisations, sign-in methods, web chat, extra APIs and cluster |
| New error code | `not_implemented` (501), [errors.md](errors.md) |

## 1. Placeholder routes

Every route in api.md rows 93–203 exists in the router, the OpenAPI document and the metrics
labels from now on, so client libraries (3.H) can be generated before the features are built.

- First the caller is checked as the route's auth says (`admin`, `jwt`, `key[inference]|jwt`), with
  the usual 401/403 errors. SCIM and worker tokens are not checked until those features land.
- Then, while every flag in the route's gate is off, it answers **403 `feature_disabled`** with `param`
  = the first flag of the gate (the gates are `manthan_gateway::planned::GATES`).
- Once one of them is on, it answers **501 `not_implemented`** (`type: server_error`).
- Routes without a flag (admin identity providers, workers, cluster, `GET /auth/providers`) answer
  501 until built.

A workstream that builds a feature moves its routes out of `planned::GATES` into real handlers. It
keeps the method, path, auth and bodies of api.md and the OpenAPI document, or changes them
through a change request.

## 2. Organisations and tenancy

![server-v1 diagram 1](img/server-v1-1.png)

<details><summary>Mermaid source</summary>

```mermaid
erDiagram
    users ||--o{ org_memberships : "member of"
    organizations ||--o{ org_memberships : "has"
    organizations ||--o{ teams : "has"
    teams ||--o{ team_memberships : "has"
    org_memberships ||--o{ team_memberships : "must exist first"
    organizations |o--o{ api_keys : "key acts in"
    organizations |o--o{ conversations : "chat acts in"
    organizations |o--o{ files : "upload acts in"
    organizations |o--o{ usage_events : "billed to"
    teams |o--o{ usage_events : "billed to"
    organizations ||--o{ scim_tokens : "provisioning"
    organizations |o--o{ identity_providers : "own SSO"
    plans |o--o{ organizations : "org plan"
```

</details>

- A person has one account and may be in **several organisations**. Personal use needs no
  organisation: everything without an `org_id` is the person's own (ADR-0020).
- Roles: `owner`, `admin`, `member`, `viewer`. What each may do is the table
  `manthan_auth::org_authz::org_allows`:

| Action | viewer | member | admin | owner |
|---|---|---|---|---|
| Read the org, its members and teams | yes | yes | yes | yes |
| Use the org's models and plan; create keys that act in the org | | yes | yes | yes |
| See org usage; change name, plan budget, MFA rule; manage members (up to admin), teams, SSO and SCIM | | | yes | yes |
| Open and export the chats, projects and files made in the org, also those of people who left (`ReadOrgContent`; each read audited) | | | yes | yes |
| Make or remove owners; delete the org | | | | yes |

- Nobody gives a role above their own (`may_assign`). The last owner cannot leave, be removed or
  be demoted (`Conflict("last_owner")`).
- **Isolation.** Every repository method that reads org data takes the `org_id`, and every chat,
  file and response method takes the owner's `user_id`. A row of another org or person is
  `NotFound`, and so 404 on the wire, never 403, so ids cannot be probed. The isolation test of the
  checklist ("two orgs fully isolated, tests over every route") runs every org route as a member of
  another org and expects 404. A member whose role is too low gets 403 `org_role_required`; the
  last-owner rule is 409 `last_owner`.
- **Acting in an org.** An API key with `org_id` always acts in that org. A JWT acts in the
  personal context unless the request names an org: the `X-Manthan-Org: org_…` header on model
  routes, or `org_id` in chat bodies. The caller must be a member whose role may use models,
  otherwise 404 (or 403 `org_role_required` for a viewer). The header is checked on every
  request, so a key of someone who left stops at once even before its revocation reaches a
  credential cache. With `orgs.enabled` off the headers are ignored and a key bound to an org is
  refused (403 `feature_disabled`). `POST /v1/me/api-keys` takes `org_id`: the caller must be a
  member who may create keys there.
- **Plans and quotas.** An org may have its own `plan_id`. Requests acting in the org use the org
  plan when one is set, otherwise the member's own plan. Plans gain `tokens_per_month` (0 = no
  monthly cap), enforced when `plans.monthly_quota.enabled` is on. Monthly counters use
  `RateLimitStore::add_window` with a key that names the UTC month
  (`month:<yyyy-mm>:user:<id>`), so a new month starts at zero.
- **Budgets.** `organizations.budget_tokens_per_month` (0 = none), `budget_alert_percent`
  (default 80) and `budget_alerted_at`. With `orgs.budgets.enabled`, a request that would pass the
  budget gets 429 `tokens_per_day_exceeded` with `param: budget_tokens_per_month` and
  `Retry-After` until the next UTC month (`param: tokens_per_month` for the monthly plan cap).
  The first time in a month the org's total passes the alert percentage, the server sets
  `budget_alerted_at`, writes the audit row `org.budget.alert` (actor `system`, visible in the
  admin console's audit log) and logs a warning. With `orgs.budgets.alert_email` on, the replica that records the alert
  also mails the org's active owners and admins with a verified address (`EmailKind::BudgetAlert`).
  This is not leader-only: the once-a-month guard is `budget_alerted_at`, as for the audit row,
  so two replicas passing the threshold at the same moment could both send. Changing the budget or the percentage clears
  `budget_alerted_at`.
- **Usage.** `usage_events` has `org_id` and `team_id` (migration 0005, index in 0007), written
  from `NewUsageEvent` for every request that acts in an org. A request names its team with
  `X-Manthan-Team: team_…` (must be a team of the acting org that the caller is in, otherwise 404;
  without an org, 400). `GET /v1/orgs/{org_id}/usage` (admins) sums the org's use by team, this
  UTC month by default; `GET /admin/usage` takes `group_by=org|team` and `org=`/`team=` filters.
- **Deleting an org** soft-deletes it (`deleted_at`): it disappears from every route at once.
  When a later job purges the row, the database removes everything bound to it (ON DELETE
  CASCADE): memberships, teams, SCIM tokens, org API keys, its own identity providers, and the
  projects, conversations, files, share links and stored responses that acted in it. Usage events
  stay, with `org_id` and `team_id` cleared (ON DELETE SET NULL), so totals remain correct.
- **Leaving an org** (or being removed, or deprovisioned by SCIM) removes the membership and team
  memberships and revokes the person's API keys bound to the org, in one transaction
  (`OrgRepo::remove_member`). Everything they made in the org stays with the org (ADR-0020): they
  lose all access to it at once (cannot open, continue, share, export or delete it), while owners
  and admins keep, read and export it with `ReadOrgContent`, each read audited. The account and
  personal use are untouched.

## 3. Sign-in methods

![server-v1 diagram 2](img/server-v1-2.png)

<details><summary>Mermaid source</summary>

```mermaid
sequenceDiagram
    participant B as Browser
    participant S as Manthan server
    participant P as Provider
    B->>S: GET /auth/sso/{provider}/start
    S->>S: IdentityProvider::start, store challenge (purpose sso, state hashed, PKCE sealed)
    S-->>B: 302 to the provider
    B->>P: sign in
    P-->>B: 302 to {public_url}/auth/callback/{provider}?code&state
    B->>S: GET /auth/callback/{provider}
    S->>S: consume challenge by state, IdentityProvider::finish
    S->>S: link or create the account, map groups to org roles
    alt second step due
        S-->>B: 202 mfa_required with challenge_id
        B->>S: POST /auth/mfa/verify
    end
    S-->>B: tokens (cookie mode) and 302 to the web UI
```

</details>

All methods end in the existing `TokenResponse` (or the refresh cookie), so sessions, refresh and
logout stay as in Phase 1. Every method has its own flag (`auth.providers.*`, `auth.mfa.*`), off by
default, and every sign-in is audited (`auth.login` with `method`).

**Challenges.** Every multi-step flow keeps its state in one `auth_challenges` row: `purpose` is
`magic_link`, `email_code`, `mfa`, `passkey_register`, `passkey_login` or `sso`. Rows are single use
(`used_at`), expire (`expires_at`), and count failed attempts (`attempts`). Only a SHA-256 of the
secret part is stored (`token_hash`), and anything secret in `data` is sealed.

- Email link token: base64url(32 random bytes); `token_hash = sha256(token)`.
- Email code: 6 digits; `token_hash = sha256("<challenge uuid>:<code>")`, so two people's codes
  never collide and the client must send `{challenge_id, code}`. After
  `auth.providers.email_code.max_attempts` wrong codes the challenge is used up.
- A second step after a password or external sign-in: a challenge with purpose `mfa` that names
  the user. `POST /auth/login` (and every other sign-in route) answers **202 `mfa_required`**
  instead of tokens when the account has TOTP or a passkey, or when `auth.mfa.required` or the
  org's `require_mfa` applies. In the last case without a second step set up yet, the response
  has `setup_required: true`, and the tokens issued after setup are normal ones.
- `POST /auth/email-login/start` always answers 202 with the same body, whether or not the
  address has an account, and is limited per address (`auth.providers.email_login.per_address_per_hour`)
  and per IP.

**TOTP.** RFC 6238, SHA-1, 6 digits, 30 s, ±1 step. The secret is sealed in `user_totp`
(`secret_sealed`, sealed with the context `totp:<user uuid>`). `last_step` stops a code from being
used twice. Setup stores a pending secret (`confirmed_at` NULL); `enable` checks a code, confirms it
and answers new recovery codes (`auth.mfa.recovery_codes`, each `xxxx-xxxx-xxxx` base32, stored as
SHA-256, used once).

**Passkeys.** WebAuthn Level 3. The relying-party id is the host of `public_url`, never the
request's `Host`. `passkeys` keeps the credential id (base64url), the COSE public key, the sign
counter (a counter that goes backwards is refused: `Conflict("sign_count")`), the AAGUID,
transports and the backup flag. After a `public_url` change old passkeys no longer match the
relying party: people sign in another way and register again; `doctor` reports passkeys whose
`rp_id` differs from the current host.

**External providers.** One `IdentityProvider` per provider (ADR-0021): OIDC for Google,
Microsoft, Apple, GitLab, Keycloak, Zitadel, Authentik, Entra and any other issuer; plain OAuth 2.0
for GitHub; SAML 2.0 (waits: no XML-signature library passes `cargo deny`, requests.md row 155; the metadata route stays 501); LDAP. The redirect URI is always `{public_url}/auth/callback/{slug}`. Identities
are linked by `(provider_id, subject)`, never by email alone.

- Just-in-time accounts: only with `auth.sso.jit_provisioning` **and** the provider's
  `jit_provisioning`. Otherwise an unknown person needs an account or an invite first. Sign-up mode
  (`auth.signup.mode`) still applies to accounts made this way, except for providers bound to an
  org.
- Linking by email: only with `auth.account_linking.by_verified_email`, only when the provider says
  the address is verified, and only to an account whose own address is verified. Otherwise a
  signed-in person links a provider from their account page.
- Groups to roles: the provider's `settings.group_roles` is a list of
  `{group, org, role}` (`manthan_auth::identity::GroupRoleRule`). At each sign-in the strongest
  matching role per org is applied (`roles_from_groups`); memberships with `source = 'sso'` that no
  longer match are removed. Manual memberships are never touched.
- An org's own SSO (`identity_providers.org_id` set) can only make memberships of that org.
- Unlinking or removing the last way to sign in is refused (`Conflict("last_method")`).
- SCIM-provisioned accounts have no password: they sign in through the org's SSO, an email link
  or code, or a password reset (request 154).

**Code shape** (requests 151 to 154): sign-in methods are the trait `manthan_auth::SignIn`,
implemented by `AuthService` (built with `AuthService::with_sign_in(deps, SignInDeps)`) and held as
`AppState.signin: Arc<dyn SignIn>`, so `Auth` kept its shape. `Auth::login` answers
`reauthentication_required` when a second step is due, so no caller can skip it; `/auth/login`
goes through `SignIn::password_login` and answers 202 `mfa_required`. An org's `require_mfa` is
enforced through `SignInDeps.orgs` (`OrgRepo::list_for_user`). Setup during sign-in
(`setup_required: true`) uses the 202's `challenge_id` instead of a limited token: setup and
enable accept it without a JWT and mark the challenge satisfied, and `/auth/mfa/verify` with the
challenge alone then issues the tokens. The edge lets form posts through on `/auth/callback/*`
(Apple's `form_post`). `IdentityRepo` has two methods beyond the first contract:
`challenge(id, now)` (read a live challenge without using it) and `set_challenge_data(id, data,
now)` (store the pending authenticator secret on the challenge). Expired `auth_challenges` rows
are purged by the leader job `auth_challenges`.

**Provider settings** (`identity_providers.settings`, JSON, checked when saved):

| Kind | Settings |
|---|---|
| `oidc` | `issuer` (https), `client_id`, `scopes` (default `openid email profile`), `claims` (`email`, `name`, `groups`), `allowed_email_domains` |
| `oauth` | preset `github` only for now: `client_id`, `allowed_orgs` (GitHub organisations), `allowed_email_domains` |
| `saml` | `idp_metadata_xml` or `idp_entity_id` + `idp_sso_url` + `idp_certificate`, `sp_entity_id` (default `{public_url}/auth/saml/{slug}/metadata`), `attributes` (`email`, `name`, `groups`), `name_id_format` |
| `ldap` | `url` (`ldaps://` or `ldap://` + StartTLS required), `bind_dn`, `search_base`, `user_filter` (default `(&(objectClass=person)(uid={username}))`), `group_attribute`, `email_attribute`, `tls_ca_pem` |

Client secrets and bind passwords are never in `settings`: they come from config
(`[auth.identity_providers.<slug>]`, source `config`) or are entered by an admin and stored in
`secret_sealed` (source `admin`). Config rows are read-only in the API except `enabled`
(`Conflict("read_only")` → 409 `read_only_resource`).

**Sealed secrets.** `SecretSealer::seal(plain, context)` returns text like
`v1:<key id>:<base64url(nonce ‖ ciphertext ‖ tag)>` with an AEAD (XChaCha20-Poly1305 or AES-256-GCM;
the crate is a change request). The key comes from config `secrets.sealing_key` (32 bytes,
base64; a list allows rotation, the first seals). Without a key, every feature that needs sealing
stays off and `doctor` says why (`SealError::NoKey`). `context` binds a sealed value to its row,
so a value copied to another row does not open.

## 4. SCIM 2.0

`/scim/v2/*` (RFC 7643/7644) with an org's SCIM token as bearer (`mks_` + base62(32 bytes);
`scim_tokens.prefix` = the first 12 characters, `token_hash` = SHA-256 of the whole token). The
token decides the org; there is no org in the path.

- Users are org memberships: `POST /Users` finds the account by email or creates it (no password;
  the person signs in through the org's SSO, a magic link or a password reset), and adds an
  `org_memberships` row with `source = 'scim'`. `active: false` or `DELETE` removes the membership
  (and team memberships), never the account. The SCIM `id` is the user's public id.
- Groups are teams of the org (`teams.external_id` = the directory's id); membership changes
  through `PATCH` with `members` operations.
- `filter` supports `userName eq`, `externalId eq` and `displayName eq`; anything else is 400 with
  `scimType: invalidFilter`. Errors on these routes use the SCIM error body
  (`manthan_protocol::manthan::scim::ScimError`), not the usual one.
- Both `application/scim+json` and `application/json` bodies are accepted; answers are
  `application/scim+json`. `PATCH /Users` reads `active` (also the strings `"True"`/`"False"`
  Entra sends) and `externalId`; the account's own name and email are not changed by an org's
  directory. `active: true` for someone deprovisioned earlier adds them back. `POST /Groups` with
  a name already used in the org is 409 `uniqueness`; the team's slug comes from the name.
- Off unless `orgs.enabled` and `orgs.scim.enabled` are on (403 in the SCIM error body). Each
  change is audited as `org.scim.*` with the token's id; `last_used_at` is updated at most once a
  minute.

## 5. Web chat

The chat UI (`web/chat`, flag `features.web_chat_ui`) talks to `/v1/conversations*`, `/v1/projects*`,
`/v1/me/memory*`, `/v1/me/chat-settings` and `/public/shares/{token}`, with the access JWT. A row
made outside an org belongs to its person; another person's id is 404. A row made in an org
(`X-Manthan-Org`) belongs to the org: membership is checked live on every request (someone who
left gets 404), and the org's owners and admins may read, list and export it, each read audited as
`org.content.read`.

- **Message tree.** `messages.parent_id` (same conversation, enforced by a composite foreign key)
  makes a tree. Sending a message with another `parent_id` edits (a new branch); regenerating adds a
  sibling answer. `conversations.current_leaf_id` is the branch on screen.
- **Answers** run through the normal router and quotas with usage endpoint `web_chat`. While
  streaming, the assistant message has `status = 'streaming'`; it becomes `complete`, `stopped`
  (`POST …/stop`), `truncated` (the model stopped at the length limit, `finish_reason = 'length'`),
  `filtered` (`finish_reason = 'content_filter'`) or `error`. `messages.finish_reason` keeps the
  model's own reason. At startup, streams left `streaming` by a crash become `error`
  (`ConversationRepo::stop_stale_streams`).
- **SSE**: `event: conversation` with a `ConversationEvent` JSON per event (`message`, `delta`,
  `reasoning`, `tool`, `artifact`, `done`, `error`), keep-alives as in [streaming.md](streaming.md).
- **Thinking**: with `features.reasoning_content` on, the model's `reasoning_content` streams as
  `reasoning` events and is stored as the first part of the answer, `{"type":"reasoning","text",
  "seconds"}`. It is never sent back to the model, nor shown on shared pages or in Markdown
  exports. `reasoning_effort` (`low`, `medium`, `high`) on send and regenerate is passed to the
  model; with the flag off it is ignored.
- **Appearance**: one non-secret cookie, `manthan_theme` (`light`, `dark`, `system`; `Path=/`,
  `SameSite=Lax`, `Secure` on https, a year), holds the theme for the front page, the signed-out
  pages, the console, the web chat and the docs. It wins over `ui.theme.mode`. The server sets
  `data-theme` on the console's and the chat's `index.html` (including `/`) from it, with
  `Vary: cookie`, so a reload paints the chosen theme at once. Signed in, the choice is the
  account's (`GET`/`PATCH /v1/me/preferences`): it is loaded after sign-in and saved on every
  change; an account without one takes the browser's. The old chat cookie `manthan_chat_theme` is
  retired: the chat moves it into `manthan_theme` once (only when `manthan_theme` is not set) and
  deletes it. The theme code is one module, `web/shared/theme` (`@manthan/theme`), used by the
  console and the chat; the docs site overrides Starlight's `ThemeProvider` and wraps its
  `ThemeSelect` to read and write the same cookie.
- **Artifacts**: versions under a stable `artifact_key`. HTML and SVG are shown only in a sandboxed
  iframe without same-origin and with a CSP that forbids network access.
- **Share links**: the token (base64url(32 bytes)) is shown once; only its SHA-256 is stored. A
  share shows the path from the first message to `upto_message_id`, never later messages, files,
  memory or the owner's ids. `org` shares need a signed-in member of that org; `public` shares need
  nothing. Each visibility has its own flag. Revoking is immediate (404 after). A share made by
  someone who has since left the org stays live until an org owner or admin revokes it (they
  can, and the link list shows who made it); revoking a person's org shares when the membership
  ends is the alternative, left for a decision (request 193).
- **Memory** is off by default twice: the flag `chat.memory.enabled` and the person's own switch
  `chat_settings.memory_enabled`. The person sees every item and can delete one or all.
- **Retention**: with `chat.retention` > 0, the leader deletes conversations not updated for that
  long (`delete_older_than`).
- **Tools**: `web_search` (through `WebSearchProvider`; the default provider is a self-hosted
  SearXNG at config `web_search.searxng.base_url`, nothing searches while `web_search.provider =
  off`), `fetch_page` (public pages only, robots.txt respected, no private, loopback or link-local
  addresses after DNS resolution, size and time limits), `run_code` (a sandbox outside the server
  process), MCP connectors registered by an admin.
- **`run_code`** (flag `chat.tools.run_code.enabled`, config `[chat.run_code]`): Python or
  JavaScript runs in a throwaway Docker or Podman container from the local image (never pulled):
  no network, read-only root, small in-memory work dir and /tmp, all capabilities dropped,
  no-new-privileges, uid 65534, process, memory (no swap), CPU, open-file and time limits; killed
  and removed at the time limit or when the person stops the answer. Runs at once are capped per
  person and in total; over the cap the model gets a "busy" error. A stored `run_code` part
  carries `language`, `exit_code`, `stdout`, `stderr`, `stdout_truncated`, `stderr_truncated`,
  `timed_out` and `files[{name, size, media_type, data_base64}]` from `out/`; text files there
  also become artifacts (key `file:<name>`). Tests use the `CodeRunner` trait with a fake runner.
- **MCP connectors** (flag `chat.tools.mcp.enabled`, config `[chat.mcp]`): Streamable HTTP only;
  sign-in none, bearer token or OAuth client credentials; connector and token URLs go through
  the same address guard as `fetch_page`. `ChatSettings` gains `connectors[{name, title, tools}]`
  for the connectors the person's plan and role may use. Tools are offered as
  `<connector>__<tool>` (at most 64 chars), at most `chat.mcp.max_tools`. Only tools the admin
  marked read-only run without asking (the server's annotations are hints only); any other call
  emits a tool event with status `waiting` (with `connector`, `connector_title`, `tool`,
  `arguments`) and waits for `POST /v1/conversations/{id}/tool-calls/{call_id}/approval`; no
  answer within 5 minutes counts as deny (status `denied`). Tool event statuses: `running`,
  `waiting`, `done`, `error`, `denied`. Not built yet: OAuth authorization code (each person
  signing in to the service), and an approval that reaches another replica than the one writing
  the answer answers `accepted: false` until it is forwarded like a stop.
- **Audit and metrics.** Audit `chat.run_code` (target the conversation; `language`, `result`,
  `exit_code`, `duration_ms`, `code_bytes`, `files` count; never the code) and `chat.mcp.call`
  (target `con_…`; `connector`, `tool`, `result`; the arguments only with the connector's
  `log_arguments` and at most 1024 bytes). Metrics `manthan_chat_code_runs_total{result}` (ok,
  failed, timeout, busy, unavailable, invalid, cancelled), histogram
  `manthan_chat_code_run_seconds`, `manthan_chat_mcp_calls_total{result}` (ok, tool_error,
  error, denied).
- Per-plan chat features are these flags with `plan` rules.

## 6. Files, rerank, transcription, Responses and Messages

- **Files.** `POST /v1/files` is multipart (`file`, `purpose`, optional `expires_after_seconds`).
  Bytes go through `FileStore` (local directory under the data dir by default, S3-compatible
  later), keyed by a random `storage_key`, never by the file name; the SHA-256 is computed while
  streaming. Limits: `files.max_bytes` per upload and `files.storage_per_user_mb` per person
  (`FileRepo::bytes_used`); both answer 413 `request_too_large` with `param` = the flag.
  Content is served with `Content-Disposition: attachment` and `X-Content-Type-Options: nosniff`.
- **Rerank.** `POST /v1/rerank`: models with the `rerank` capability (llama-server `--reranking`,
  vLLM and SGLang score APIs). Usage endpoint `rerank`.
- **Transcription.** `POST /v1/audio/transcriptions`: a whisper.cpp sidecar managed like
  `llama-server`. Usage endpoint `transcriptions`; usage counts seconds of audio as prompt tokens
  (1 s = 1 token) so quotas apply.
- **Responses.** `POST /v1/responses` translates to chat completions and back; stored responses
  (`stored_responses`, body JSON, owner, `expires_at` = now + `api.responses.store_ttl`) make
  `previous_response_id` work for the same caller only.
- **Messages.** `POST /v1/messages` translates the Anthropic shape. Errors on this route use the
  Anthropic error body (`manthan_protocol::anthropic::MessagesError`), with the Manthan code in the
  `x-manthan-error-code` header. Usage endpoint `messages`.

## 7. Engines and workers

- `WorkerEngine`: `llama_server`, `vllm`, `sglang`. A worker registers with
  `POST /internal/workers/register` and a worker token (config `cluster.workers.tokens`, stored as
  SHA-256 in `workers.token_hash`), sends heartbeats, and is marked `down` after
  `ops.workers.heartbeat_timeout` (`WorkerRepo::mark_silent_down`). Every replica runs this
  sweep (`manthan_gateway::workers::spawn_sync`, every third of the timeout) and then reloads its
  worker directory; the update is idempotent. Moving the sweep under the leader lock, keeping the
  reload on every replica, is left for later (request 211).
- `ModelDetails` (`manthan-router`) carries `adapter`, `fallbacks`, `tool_call_format`, `engine`
  and `openai_compat`; the gateway splits a leading `<think>` block into `reasoning_content`
  (flag `api.think_tag_split`) only for `openai_compat` backends (request 221).
- The `base_url` a worker announces must match config `cluster.workers.allowed_base_urls`; the
  server never connects to an address that is not on that list.
- `routing.prefix_affinity`, `routing.kv_admission`, `routing.lora_adapters`,
  `routing.fallbacks.enabled` and `api.tool_call_normalisation` switch the smarter routing on.

## 8. Cluster mode

- One server needs nothing new. A cluster is several replicas on one Postgres plus Valkey, selected
  by config `cluster.mode = "cluster"` and `cluster.valkey_url` (secret). Cluster mode also needs a
  `postgres://` `database.url` and an explicit `auth.jwt.key_file`; config validation refuses it
  otherwise and warns about `files.store = "local"` and a missing sealing key. Crate
  `manthan-cluster` holds what replicas share besides the database; the Valkey client is our own
  (RESP2 over TCP or TLS), because the usual client crates do not pass `cargo deny`.
- `RateLimitStore` now has window counters (`add_window`, `get_window`) and concurrency slots
  (`acquire_slot`, `release_slot`) and `check`. The in-memory store keeps its behaviour; a Valkey
  store implements the same trait. Its default methods keep the existing test stores compiling. A
  shared store that cannot be reached fails closed for `take` (or open, config
  `cluster.rate_limit_unavailable`) and reads counters as 0, and `/readyz` reports `valkey`.
  `ValkeyRateLimitStore` runs each operation as one Lua script on server time, so replicas with
  skewed clocks share one bucket. In cluster mode the router takes a concurrency slot per user
  (`concurrent_streams`) and per key (`limits.max_concurrent_per_key`) with `acquire_slot` at
  admission, renews it every third of `cluster.stream_slot_lease` and releases it when the request
  ends; a crashed replica's slots come back after one lease. A chat stop that reaches another
  replica is passed to the replica writing the answer over pub/sub.
- `FlagChangeFeed`: the replica that changes a flag publishes the keys; every replica reloads at
  once. The database poll stays (`cluster.flags_poll_interval`), so a lost message only delays a
  change; after a Valkey reconnection every replica reloads. One server uses `LocalFlagChangeFeed`.
- Auth events on the same connection (channel `events:auth`): revoked session families and users
  (`RevocationPeer` of `SessionRegistry`), credential-cache invalidations (`SharedCredentialCache`)
  and login-throttle failures and resets (`SharedAttemptLimiter`). Each replica keeps its in-process
  state and applies the others' events; the database stays the source of truth (5 s cache TTL,
  5 s revocation sync). An access token of an unknown session family is looked up once
  (`SessionRepo::family`). Known limit: the refresh replay window (a retried refresh within a few
  seconds gets the same answer) is per process, so a retry that lands on another replica counts as
  reuse and revokes the family; load balancers should retry `POST /auth/refresh` on the same
  replica or not at all.
- Each replica announces itself (`node:<id>`, 30 s expiry) with its version, JWT `kid` and sealing
  key id; `doctor` (checks `cluster`, `valkey`, `bucket`) compares them.
- `LeaderElection` (`manthan-db::cluster`): background jobs run on one replica per job: usage
  and audit retention, chat retention, the challenge purge and expired files. Two idempotent jobs
  still run on every replica: the worker sweep (§ 7) and the hourly purge of expired stored
  responses (`manthan_gateway::responses_api::spawn_purge`, `ResponseRepo::purge_expired`); budget
  alerts are not leader-only either (§ 2). The lease is a `leader_leases` row (`acquire`, `renew`, `release`, with a `term` that grows
  when the holder changes); `SingleNodeLeader` always leads. `run_leader_job` renews every third
  of `cluster.leader_lease` and runs a step every `cluster.job_interval` while leading. The server
  runs `files_sweep`, `auth_challenges`, `chat_retention` and `retention` (usage and audit rows
  past `privacy.*_retention_days`) this way, in single mode too
  (`crates/manthan-server/src/cluster.rs`, `spawn_jobs`). The `retention` job was new behaviour
  for single servers too (request 206): the first run deletes usage older than 90 days and audit
  entries older than 365 by default, so raise the flags first if that history must stay.
- `/readyz` extra checks: `ReadyCheck` trait and `ReadyCache::with_checks` (the default cache
  has none); cluster mode adds the `valkey` check (request 204). `SessionRepo::family` lets any
  replica check an access token of a session it has not seen against the database (request 205).
- `files.store = "s3"`: `S3FileStore` (Signature Version 4, path or virtual-host style, one `PUT`
  up to 8 MiB, multipart above with an abort on any failure).

## 9. Abuse reports and status

- `POST /v1/reports` (flag `abuse.reports.enabled`, `abuse.reports.per_day`). Admins list and
  resolve reports (`ReportRepo::decide`, `Conflict("already_decided")`); resolving can revoke a share
  or disable the account. Audited `report.resolve`.
- `GET /public/status` (flag `ops.status_page.enabled`): overall state and each public model's
  state, nothing internal; an optional note from flag `ops.status_page.message` (api.md § Public
  status).
- `abuse.moderation.enabled`: prompts are checked by the moderation model named in config before
  answering.

### Privacy requests

- `POST /v1/me/export` (flag `features.account_export`, off by default): the person's own data
  as one JSON file (api.md § Own data): profile, sign-in methods without secrets, API key
  metadata, session families (`SessionRepo::families_of`), usage per model, organisations,
  personal conversations, projects, files (metadata), memory and chat settings. Org-owned data is
  left out. 5 per person per hour. Audited `user.export`.
- `POST /v1/me/delete` (flag `features.account_delete`, off by default): the typed address and a
  recent login (`Accounts::confirm_recent_login`, the rule of `POST /v1/me/api-keys`); refused
  with 409 `last_owner` for the only owner of an org and 422 for the last active admin. Then
  `Accounts::delete_own_account` (soft delete, sessions and keys revoked, caches told, audited
  `user.delete`), personal chats, projects and files deleted, and the erasure of
  `UserRepo::anonymise` (audited `user.anonymise`). Erasure also removes linked identities,
  passkeys, TOTP, recovery codes, sign-in challenges, memory and chat settings (db-schema.md §
  users), for the admin's erasure too.
- The account page of the web console shows **Your data** (download, and delete with a typed
  confirmation) only while the flags are on.

## 10. Config keys planned for these features

Infrastructure stays in config, not flags (fixed decision: no URLs or hosts in flags). Each
workstream adds its keys to [config.md](config.md) with its feature:

| Key | For |
|---|---|
| `secrets.sealing_key` (secret, list) | `SecretSealer` |
| `[auth.identity_providers.<slug>]` | config providers: kind, preset, display name, settings, `client_secret` / `bind_password` (secret) |
| `cluster.mode`, `cluster.node_id`, `cluster.valkey_url` (secret) | cluster mode |
| `cluster.workers.tokens` (secret list), `cluster.workers.allowed_base_urls` | worker registration |
| `files.store` (`local` or `s3`), `files.dir`, `files.s3.*` | `FileStore` |
| `web_search.searxng.base_url` | the SearXNG provider |
| `backends.whisper.*` | the transcription sidecar |
| `abuse.moderation.model` | moderation |

## 11. Traits

| Trait | Crate | Fake or local implementation | Notes |
|---|---|---|---|
| `OrgRepo` | `manthan-db::tenancy` | `testing::MemoryAppDb` | orgs, memberships, teams, SCIM tokens; last-owner rule |
| `IdentityRepo` | `manthan-db::identity` | `MemoryAppDb` | providers, linked identities, passkeys, TOTP, recovery codes, challenges |
| `ConversationRepo`, `ResponseRepo` | `manthan-db::chat` | `MemoryAppDb` | projects, conversations, messages, artifacts, shares, memory, settings; stored responses |
| `FileRepo`, `FileStore` | `manthan-db::files` | `MemoryAppDb`, `MemoryFileStore` | metadata and bytes; `FileStore::put` streams and enforces `max_bytes` |
| `LeaderElection`, `WorkerRepo` | `manthan-db::cluster` | `SingleNodeLeader`, `MemoryLeader`, `MemoryAppDb` | |
| `ReportRepo` | `manthan-db::reports` | `MemoryAppDb` | |
| `IdentityProvider`, `IdentityProviders` | `manthan-auth::identity` | `testing::FakeIdentityProvider`, `StaticIdentityProviders` | OIDC, OAuth, SAML and LDAP in one shape |
| `SecretSealer` | `manthan-auth::identity` | `testing::FakeSealer` (labels only, not secret) | |
| `RateLimitStore` | `manthan-router` | `MemoryRateLimitStore`, `testing::SimpleRateLimitStore` | new methods have defaults |
| `FlagChangeFeed` | `manthan-flags::change_feed` | `LocalFlagChangeFeed` | |
| `WebSearchProvider` | `manthan-tools::web_search` | `testing::FakeWebSearch` | |

The new repositories are **not yet in `manthan_db::Repos`**: there is no SQL implementation yet
(the contract adds no SQL stubs, like Phase 1). The workstream that writes a repository's SQL adds
it to `Repos` and the shared db test suite, so the suite runs on SQLite and Postgres
(request row in [requests.md](../phases/requests.md)).

Changes made while building (for the record; all in the shared db suite on SQLite, Postgres and
the memory fake):
- Organisations (request 160): `OrgRepo::remove_member(org_id, user_id, now)` also revokes the
  person's API keys bound to the org; `set_member_external_id`, `member_by_external_id`,
  `scim_token_used`, `count_members`; `MembershipRow.external_id`; `OrganizationPatch.slug`,
  `TeamPatch.slug`; `org_id` on API keys (`ApiKeyRow`, `NewApiKey`, `ApiKeyAuth`, `ApiKey`,
  `CreateApiKeyRequest`); `tokens_per_month` on plans (serde default 0); `NewUsageEvent.org_id` /
  `team_id`, `UsageGroupBy::{Org, Team}`, `UsageQuery.org_id` / `team_id`; error codes
  `org_role_required` (403) and `last_owner` (409). Migration 0007.
- Web chat (request 191): `manthan_db::chat::Reader` = `Owner(user)` | `Org(org)` on every
  conversation, project, artifact and share read; `ConversationRepo::delete_personal_conversations`;
  `FileRepo::org_get` / `org_list`; `share_links.show_name`; `messages.finish_reason`. Migration
  0009. Org rows are checked against live membership on each request, and a read of another
  person's row by an owner or admin writes `org.content.read` (`manthan_gateway::chat::access`,
  request 161).
- Files (request 170): the extra-APIs work owns the `files` table and its SQL (`sql/files.rs`,
  `LocalFileStore`); migration 0008 only adds `files_expires_idx`.
- Shared state (requests 172, 212): `AppState.files`, `AppState.workers: Arc<WorkerDirectory>`,
  `Repos.files`, `Repos.workers`, `Repos.responses`, `Config.files`, `Config.images`,
  `BackendsConfig.whisper`, `Config.cluster` (with `workers`), `Router::details` and
  `ModelDetails`, `SseFrame::Event {name, data}`, `sse::Chunk` defaults `frames`, `done_frame`,
  `error_frame`.

## 12. Open questions

Recorded for the coordinator and the user; none blocks the workstreams.

1. The AEAD crate for `SecretSealer` and the crates for OIDC, SAML, LDAP, WebAuthn, TOTP and Valkey
   are not chosen. Candidates are listed in requests.md; all must pass `cargo deny`. Sign-in
   chose `chacha20poly1305`, `aws-lc-rs` (WebAuthn, id tokens, TOTP written on it) and `ldap3`;
   SAML waits (requests.md rows 150 and 155).
2. Ownership of the SQL repositories: `manthan-db` belongs to 3.D, but 3.A, 3.B and 3.F need their
   repositories. Proposal: each writes its own module's SQL in `manthan-db` under 3.D's review.
3. `usage_events.org_id` and `team_id` exist but nothing writes them yet; 3.B extends
   `NewUsageEvent`.
4. Decided by the user on 2026-12-25: chats, projects and files made in an org stay with the org
   when a member leaves or is removed. The person loses all access to them at once; org owners
   and admins can keep, read and export them, each read audited (ADR-0020).
5. A Valkey `RateLimitStore` can fail; the trait stays infallible and the store fails closed. If
   3.D wants errors in the signature, that is a change request against this contract.

## 13. Left for later

Accepted and not built; recorded here so they are not lost (requests.md rows in brackets).

**API gaps the console and account pages show around**
- `GET /admin/stats` extras: `email.configured`, whether `public_url` is reachable, per-model
  recent tokens a second, machine memory in use; an actor email or name on `GET /admin/audit`
  rows [122, 128].
- `PATCH /v1/me` (display name, email change with re-verification), `GET /v1/me/sessions` and
  `DELETE /v1/me/sessions/{id}` [123]; `two_step` and a passkey count on `User`, and an admin
  action to remove someone's authenticator app [156].
- `GET /admin/api-keys` (all keys, paged, with owner) and a per-key model list on create [124].
- `POST /auth/invites/preview` `{code}` → `{inviter_name, plan_display_name, expires_at}`,
  rate-limited like sign-up [127].
- Models: restart action, last request time and time until idle unload, default chat and
  embedding model; usage `group_by=hour`; pending invitees with "Resend" and an email on admin
  invites; a person's last request time; per-person limit exceptions with an end date; keys per
  person per plan; "queue until the minute is over" instead of refusing; a read-only
  `GET /admin/server`; an end date on flag overrides [128]. Built from that list:
  `GET /admin/email/status` and `POST /admin/email/test` [130].
- `chat_template_kwargs.enable_thinking` (or `reasoning_effort: "none"` mapped to it for
  `vllm`/`sglang` models), behind a flag, so "Off" stops Qwen-style thinking; today the gateway
  never forwards `chat_template_kwargs` [196, 223]. Needs a decision.
- `POST /v1/tokenize` for the agent's exact token counts ([agent-interfaces.md § Left for
  later](agent-interfaces.md#left-for-later)) [99].

**Email** [131]: an Amazon SES v2 mailer (`email.mailer = "ses"`); bounce and complaint webhooks
(SES via SNS, Resend, Postmark) that mark addresses undeliverable; a persistent outbox so retries
survive a restart; a `manthan-server email test <to>` command; the mail brand from the `ui.theme.*`
flags instead of `email.product_name` / `email.accent`.

**Sign-in** [155, 157]: SAML (waits for a pure-Rust XML-signature crate that passes `cargo deny`;
the metadata route stays 501 and creating a `kind: saml` provider answers 501); linking a provider
from the account page while signed in; config-file providers bound to an org; `doctor` listing
passkeys made for an earlier `public_url` host.

**Files and audio** [177]: using uploaded files by id inside chat messages; streaming
transcriptions. (The S3 `FileStore` and the leader-only expired-upload sweep are built.)

**Cluster** [211]: the worker sweep and the stored-response purge under the leader lock.

**Metrics** [214]: registering the routing and worker metrics in `manthan-telemetry` with help
text, which needs `worker`, `kind` and `mode` in the allowed labels of the no-user-labels test.

**Console and tooling** [126, 174, 198]: the console's capability picker (`web/admin`
`CAPABILITIES`) does not offer `rerank` and `transcription` yet; the CI step `svelte-check` (it
runs `tsc --noEmit`) and its comments should say `typecheck`; the threat-catalogue test reads only
`.ts`/`.js` under `web/admin/src` and should also read `.tsx`; the console's dev server reads
`MANTHAN_DEV_API`, a `MANTHAN_*` name, where the chat's uses `CHAT_DEV_*`.
