// Shared API fixtures for screen tests.
import type { AdminModel, AdminStats, ApiKey, AuditEntry } from '../lib/api/types';

export function key(over: Partial<ApiKey> = {}): ApiKey {
  return {
    id: 'key_1', object: 'api_key', name: 'Laptop', prefix: 'mk_live_ab', scopes: ['inference', 'me:read'], priority: 'interactive',
    created_at: 1, expires_at: null, last_used_at: null, revoked_at: null, ...over,
  };
}

export function model(name: string, over: Partial<AdminModel['runtime']> = {}): AdminModel {
  return {
    id: `mdl_${name}`, object: 'model', name, display_name: name, source: 'config', backend: 'llama_server', capabilities: ['chat'],
    path: null, mmproj_path: null, url: null, ctx_size: 8192, parallel: 2, max_output_tokens: 2048, memory_estimate_mb: null,
    aliases: [], owned_by: 'manthan',
    effective: { enabled: true, allowed_plans: [], load_mode: 'on_demand', idle_unload: '10m', max_context: 8192 },
    runtime: { state: 'ready', slots_total: 2, slots_busy: 1, queue_depth: 0, loaded_at: 1, last_error: null, ...over },
    created_at: 1, updated_at: 1,
  };
}

export const stats: AdminStats = {
  models: { ready: 1, loading: 0, total: 1 }, active_streams: 1, queued: 0, tokens_today: 15_300, requests_today: 1284,
  users: { total: 3, active_today: 2 }, checks: { db: 'ok', models: 'ok' }, version: '0.1.0', uptime_s: 3 * 86400 + 4 * 3600,
};

export function audit(over: Partial<AuditEntry> = {}): AuditEntry {
  return {
    id: 'aud_1', occurred_at: Math.floor(Date.now() / 1000), actor_kind: 'user', actor_user_id: 'usr_self', actor_api_key_id: null,
    action: 'api_key.create', target_kind: 'api_key', target_id: 'key_1', outcome: 'success', ip: '127.0.0.1', user_agent: 'test',
    request_id: 'req_1', details: {}, ...over,
  };
}
