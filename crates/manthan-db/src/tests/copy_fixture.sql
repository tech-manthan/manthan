-- Rows in every table, for the SQLite-to-PostgreSQL copy tests. `U(n)` becomes a UUID whose
-- last group is n, `H(n)` a 64-character hex digest of n, and `$T` a time in milliseconds.
-- Children sort before their parents in tables that refer to themselves (users, sessions,
-- messages, stored_responses), so a copy in key order alone would break a reference.
-- The values reach the limits of the CHECKs and mix nulls, both booleans, quotes, newlines,
-- non-ASCII text and JSON.

UPDATE plans SET description = 'changed ' || char(10) || 'by the admin', tokens_per_month = 1000000000000000
    WHERE name = 'free';
INSERT INTO plans (id, name, display_name, description, rpm, tokens_per_day, concurrent_streams,
    max_context, max_output_tokens, allowed_models, priority_max, builtin, created_at, updated_at,
    deleted_at, tokens_per_month)
VALUES (U(77), 'team', 'Team “plus”', '', 2147483647, 1000000000000000, 0, 1, 2147483647,
    '["qwen3-4b","*"]', 'batch', FALSE, 0, 253402300799999, NULL, 0);

INSERT INTO users (id, email, email_normalized, display_name, role, plan_id, status, signup_source,
    invited_by, email_verified_at, last_login_at, created_at, updated_at, deleted_at, theme)
VALUES
    (U(9), 'Boss@Example.test', 'boss@example.test', 'Bößé "the boss" O''Neil 🙂', 'admin',
        '01a28b99-2800-7000-8000-000000000003', 'active', 'cli', NULL, $T, 253402300799999, $T, $T,
        NULL, 'dark'),
    (U(2), 'kid@example.test', 'kid@example.test', '', 'member',
        '01a28b99-2800-7000-8000-000000000002', 'disabled', 'invite', U(9), NULL, NULL, 0, 0,
        NULL, NULL),
    (U(1), 'grandkid@example.test', 'grandkid@example.test', 'tab	and' || char(10) || 'newline',
        'member', U(77), 'active', 'invite', U(2), NULL, NULL, $T, $T, $T, 'system'),
    (U(20), 'self@example.test', 'self@example.test', 'invited themselves', 'member',
        '01a28b99-2800-7000-8000-000000000001', 'active', 'open', U(20), NULL, NULL, $T, $T, NULL,
        NULL),
    (U(21), 'c1@example.test', 'c1@example.test', '', 'member',
        '01a28b99-2800-7000-8000-000000000001', 'active', 'waitlist', NULL, NULL, NULL, $T, $T,
        NULL, NULL);
INSERT INTO users (id, email, email_normalized, display_name, role, plan_id, status, signup_source,
    invited_by, created_at, updated_at)
VALUES (U(22), 'c2@example.test', 'c2@example.test', '', 'member',
    '01a28b99-2800-7000-8000-000000000001', 'active', 'admin', U(21), $T, $T);
-- Two users who invited each other: only one statement can insert both.
UPDATE users SET invited_by = U(22) WHERE id = U(21);

INSERT INTO credentials_password (user_id, password_hash, created_at, updated_at)
VALUES (U(9), '$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNo', $T, $T);

INSERT INTO sessions (id, family_id, user_id, token_hash, parent_id, client_kind, user_agent, ip,
    auth_time, created_at, expires_at, family_expires_at, last_used_at, rotated_at, revoked_at,
    revoked_reason)
VALUES
    (U(31), U(31), U(9), H(1), NULL, 'browser', 'Mozilla/5.0 "x"', '192.0.2.1', $T, $T, $T + 1, $T + 2,
        $T, $T, NULL, NULL),
    (U(30), U(31), U(9), H(2), U(31), 'browser', '', '', $T, $T, $T + 1, $T + 2, NULL, $T, NULL, NULL),
    (U(29), U(31), U(9), H(3), U(30), 'cli', '', '2001:db8::1', $T, $T, $T + 1, $T + 2, NULL, NULL, $T,
        'logout');

INSERT INTO organizations (id, slug, display_name, plan_id, require_mfa, budget_tokens_per_month,
    budget_alert_percent, budget_alerted_at, settings, created_by, created_at, updated_at,
    deleted_at)
VALUES (U(40), 'acme', 'Acme Ünïcode', U(77), TRUE, 1000000000000000, 100, NULL,
    '{"a":[1,2.5,{"b":null}],"s":"quote \" and \\ slash"}', U(9), $T, $T, NULL);
INSERT INTO org_memberships (id, org_id, user_id, role, source, created_at, updated_at, external_id)
VALUES (U(41), U(40), U(9), 'owner', 'scim', $T, $T, 'ext-1'),
       (U(39), U(40), U(2), 'viewer', 'manual', $T, $T, NULL);
INSERT INTO teams (id, org_id, slug, display_name, description, external_id, created_at,
    updated_at, deleted_at)
VALUES (U(42), U(40), 'core', 'Core', '', NULL, $T, $T, NULL);
INSERT INTO team_memberships (team_id, org_id, user_id, source, created_at)
VALUES (U(42), U(40), U(9), 'scim', $T), (U(42), U(40), U(2), 'manual', 0);

INSERT INTO api_keys (id, user_id, name, prefix, key_hash, scopes, priority, created_at,
    expires_at, last_used_at, last_used_ip, revoked_at, org_id)
VALUES (U(43), U(9), 'key ''one''', 'mk_abcdefghi', H(5), '["inference","me:read"]', 'batch', $T,
    253402300799999, NULL, NULL, NULL, U(40));

INSERT INTO invites (id, code_hash, code_hint, created_by, role, plan_id, max_uses, uses_count,
    email_lock, note, source, created_at, expires_at, revoked_at)
VALUES (U(44), H(6), 'ABCD', U(9), 'member', '01a28b99-2800-7000-8000-000000000002', 2147483647,
    1, 'kid@example.test', 'for the kid', 'admin', $T, $T + 1000, NULL);
INSERT INTO invite_redemptions (id, invite_id, user_id, ip, redeemed_at)
VALUES (U(45), U(44), U(2), '192.0.2.7', $T);
INSERT INTO waitlist (id, email, email_normalized, display_name, message, status, ip, created_at,
    decided_at, decided_by, decision_note, invite_id)
VALUES (U(46), 'W@x.test', 'w@x.test', '', 'please' || char(13) || char(10) || 'let me in',
    'approved', '', $T, $T, U(9), 'ok', U(44));

INSERT INTO models (id, name, display_name, source, backend, capabilities, path, sha256,
    mmproj_path, mmproj_sha256, url, settings, ctx_size, max_context, max_output_tokens, load_mode,
    idle_unload_ms, memory_estimate_mb, allowed_plans, enabled, owned_by, created_at, updated_at,
    deleted_at)
VALUES (U(47), 'qwen3-4b', 'Qwen', 'admin', 'llama_server', '["chat"]', 'qwen.gguf', H(7), NULL,
    NULL, NULL, '{"extra_args":["--jinja"]}', 4096, 4096, 1024, 'always', 1000000000000,
    2147483647, '["*"]', FALSE, 'manthan', $T, $T, NULL);
INSERT INTO model_aliases (id, alias, model_id, source, created_at, updated_at)
VALUES (U(48), 'fast', U(47), 'admin', $T, $T);
INSERT INTO model_downloads (id, source, repo, revision, files, model_name, request, status,
    bytes_total, bytes_done, error_code, error_message, license, license_accepted, model_id,
    created_by, created_at, updated_at, finished_at, runner_id, lease_until)
VALUES (U(54), 'huggingface', 'org/repo', 'main', '["a.gguf"]', 'm', '{}', 'done',
    9007199254740992, 9007199254740992, NULL, NULL, 'apache-2.0', TRUE, U(47), U(9), $T, $T, $T,
    NULL, NULL);

INSERT INTO flag_overrides (id, flag_key, value_json, note, updated_by, created_at, updated_at)
VALUES (U(49), 'features.web_chat_ui', 'true', 'on for everyone', U(9), $T, $T);
INSERT INTO flag_rules (id, flag_key, priority, match_json, value_json, enabled, description,
    created_by, created_at, updated_at)
VALUES (U(50), 'features.web_chat_ui', -2147483648, '{"percent":5}', 'false', FALSE, 'd', NULL,
    $T, $T);
INSERT INTO audit_log (id, occurred_at, actor_kind, actor_user_id, actor_api_key_id, action,
    target_kind, target_id, outcome, ip, user_agent, request_id, details)
VALUES (U(51), $T, 'cli', NULL, NULL, 'user.create', 'user', U(9), 'success', '', 'ua', 'r',
    '{"new":{"x":"ü"}}');
INSERT INTO email_tokens (id, user_id, purpose, token_hash, email, created_at, expires_at, used_at)
VALUES (U(52), U(9), 'password_reset', H(8), 'boss@example.test', $T, $T + 1, NULL);
INSERT INTO device_codes (id, device_code_hash, user_code, client_id, scopes, status, user_id,
    interval_secs, ip, created_at, expires_at, decided_at, last_polled_at, approved_family_id)
VALUES (U(53), H(9), 'BCDFGHJK', 'manthan-cli', '[]', 'approved', U(9), 5, '', $T, $T + 1, $T, NULL,
    U(31));

INSERT INTO scim_tokens (id, org_id, name, prefix, token_hash, created_by, created_at,
    last_used_at, revoked_at)
VALUES (U(55), U(40), 't', 'scim_abcdefg', H(10), U(9), $T, NULL, NULL);
INSERT INTO identity_providers (id, slug, kind, preset, display_name, org_id, source, enabled,
    settings, secret_sealed, jit_provisioning, created_at, updated_at, deleted_at)
VALUES (U(56), 'corp', 'oidc', 'keycloak', 'Corp', U(40), 'admin', TRUE, '{}', 'sealed:abc', TRUE,
    $T, $T, NULL);
INSERT INTO user_identities (id, user_id, provider_id, subject, email, email_verified, groups,
    created_at, last_login_at)
VALUES (U(57), U(9), U(56), 'sub-1', 'b@x', TRUE, '["g"]', $T, NULL);
INSERT INTO passkeys (id, user_id, credential_id, public_key, sign_count, rp_id, name, aaguid,
    transports, backup_eligible, created_at, last_used_at)
VALUES (U(58), U(9), 'cred', 'pk', 4294967295, 'example.test', 'Phone', '', '["usb"]', TRUE, $T,
    NULL);
INSERT INTO user_totp (user_id, secret_sealed, confirmed_at, last_step, created_at, updated_at)
VALUES (U(9), 'sealed', $T, 1000000000000, $T, $T);
INSERT INTO recovery_codes (id, user_id, code_hash, created_at, used_at)
VALUES (U(59), U(9), H(11), $T, NULL);
INSERT INTO auth_challenges (id, purpose, token_hash, user_id, email_normalized, data, attempts,
    ip, created_at, expires_at, used_at)
VALUES (U(60), 'mfa', H(12), U(9), NULL, '{}', 1000, '', $T, $T + 1, NULL);

INSERT INTO projects (id, user_id, org_id, name, instructions, archived_at, created_at, updated_at)
VALUES (U(61), U(9), NULL, 'Proj', 'be kind', NULL, $T, $T);
INSERT INTO conversations (id, user_id, org_id, project_id, title, model, instructions, pinned,
    archived_at, current_leaf_id, created_at, updated_at)
VALUES (U(62), U(9), NULL, U(61), 'Title 🙂', 'qwen3-4b', '', TRUE, NULL, U(63), $T, $T);
INSERT INTO messages (id, conversation_id, parent_id, role, content, model, status, error_code,
    prompt_tokens, completion_tokens, created_at, finish_reason)
VALUES
    (U(65), U(62), NULL, 'user', '[{"type":"text","text":"hi\nthere"}]', NULL, 'complete', NULL,
        0, 0, $T, NULL),
    (U(64), U(62), U(65), 'assistant', '[]', 'qwen3-4b', 'error', 'upstream', 4294967295, 0, $T,
        NULL),
    (U(63), U(62), U(64), 'assistant', '[{"type":"text","text":"ok"}]', 'qwen3-4b', 'complete',
        NULL, 1, 4294967295, $T, 'stop');
INSERT INTO artifacts (id, conversation_id, message_id, artifact_key, version, kind, title,
    language, content, created_at)
VALUES (U(66), U(62), U(63), 'k', 2147483647, 'code', '', 'rust', 'fn main() {}', $T);
INSERT INTO files (id, user_id, org_id, purpose, filename, media_type, bytes, sha256, storage_key,
    status, created_at, expires_at)
VALUES (U(67), U(9), NULL, 'chat', 'a.txt', 'text/plain', 0, H(13), 'files/ab/cd', 'uploaded', $T,
    NULL);
INSERT INTO project_files (project_id, file_id, added_at) VALUES (U(61), U(67), $T);
INSERT INTO share_links (id, conversation_id, created_by, visibility, org_id, token_hash,
    upto_message_id, created_at, expires_at, revoked_at, show_name)
VALUES (U(68), U(62), U(9), 'org', U(40), H(14), U(63), $T, NULL, NULL, TRUE);
INSERT INTO memory_items (id, user_id, content, source, conversation_id, created_at, updated_at)
VALUES (U(69), U(9), 'likes tea', 'user', U(62), $T, $T);
INSERT INTO chat_settings (user_id, custom_instructions, memory_enabled, settings, updated_at)
VALUES (U(9), '', TRUE, '{"default_model":"qwen3-4b"}', $T);
INSERT INTO stored_responses (id, user_id, org_id, previous_id, model, body, created_at, expires_at)
VALUES (U(72), U(9), NULL, NULL, 'qwen3-4b', '{"input":[]}', $T, $T + 1),
       (U(71), U(9), U(40), U(72), 'qwen3-4b', '{"input":[],"output":"ü"}', $T, $T + 1);

INSERT INTO leader_leases (name, holder, lease_until, acquired_at, term)
VALUES ('retention', 'r1', $T, $T, 3);
INSERT INTO workers (id, name, engine, base_url, models, status, capacity, token_hash,
    registered_at, last_heartbeat_at)
VALUES (U(73), 'w', 'vllm', 'http://10.0.0.1:8000', '[]', 'down', '{}', H(15), $T, $T);
INSERT INTO abuse_reports (id, reporter_id, target_kind, target_id, reason, details, status,
    resolved_by, resolution_note, created_at, resolved_at, action)
VALUES (U(74), U(2), 'message', U(63), 'spam', '', 'resolved', U(9), '', $T, $T, 'revoke_share');
INSERT INTO usage_events (id, request_id, user_id, api_key_id, model_id, model_name,
    requested_model, endpoint, stream, priority, status, error_code, prompt_tokens,
    completion_tokens, cached_tokens, queue_ms, ttft_ms, duration_ms, created_at, org_id, team_id)
VALUES (U(75), 'req', U(9), U(43), U(47), 'qwen3-4b', 'fast', 'web_chat', TRUE, 'agent', 'ok',
    NULL, 4294967295, 0, 0, 0, NULL, 4294967295, $T, U(40), U(42));
INSERT INTO usage_rejections (id, created_at, user_id, api_key_id, org_id, team_id, model_name,
    error_code, requests)
VALUES (U(76), 1800000000000, U(9), NULL, NULL, NULL, 'm', 'rate_limited', 9007199254740991);
INSERT INTO mcp_connectors (id, name, title, url, enabled, auth_kind, secret_sealed, settings,
    tools, tools_checked_at, created_by, created_at, updated_at)
VALUES (U(80), 'docs', 'Docs', 'https://mcp.example.com/mcp', TRUE, 'bearer', 'sealed',
        '{"read_only_tools":["search"]}', '[{"name":"search"}]', $T, U(9), $T, $T),
       (U(81), 'plain', 'Plain', 'https://mcp.example.com/plain', FALSE, 'none', NULL, '{}', '[]',
        NULL, NULL, $T, $T);
