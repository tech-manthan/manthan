// `client.admin`: the admin API (`/admin/*`). Every call needs an admin's signed-in session
// (`client.auth.login`); API keys are refused there by design.

import type {
  AdminModel,
  AdminStats,
  AdminUser,
  ApiKey,
  AuditEntry,
  CreateInviteRequest,
  CreateUserRequest,
  CreatedInvite,
  FlagExplanation,
  FlagRule,
  FlagView,
  Invite,
  ModelAlias,
  Page,
  Plan,
  RuleRequest,
  SetOverrideRequest,
  UpdateModelRequest,
  UpdateUserRequest,
  UsageBucket,
  UsageEvent,
  WaitlistDecisionRequest,
  WaitlistEntry,
} from '../generated/types.ts';
import { type CallOptions, type PageQuery, Resource, seg } from './core.ts';

/** A list that is not paginated. */
export interface List<T> {
  object: string;
  data: T[];
}

/** A JSON object whose shape the server documents in prose (docs: HTTP API reference). */
export type JsonObject = Record<string, unknown>;

type Query = Record<string, string | number | boolean | null | undefined>;

/** `client.admin.users`. */
export class AdminUsers extends Resource {
  list(query: PageQuery = {}, o: CallOptions = {}): Promise<Page<AdminUser>> {
    return this.client.request('GET', '/admin/users', { ...o, query });
  }
  create(body: CreateUserRequest, o: CallOptions = {}): Promise<AdminUser> {
    return this.client.request('POST', '/admin/users', { ...o, body });
  }
  retrieve(userId: string, o: CallOptions = {}): Promise<AdminUser> {
    return this.client.request('GET', `/admin/users/${seg(userId)}`, o);
  }
  update(userId: string, body: UpdateUserRequest, o: CallOptions = {}): Promise<AdminUser> {
    return this.client.request('PATCH', `/admin/users/${seg(userId)}`, { ...o, body });
  }
  /** Soft delete: revokes the user's sessions and keys. */
  delete(userId: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/admin/users/${seg(userId)}`, o);
  }
  revokeSessions(userId: string, o: CallOptions = {}): Promise<{ revoked: number }> {
    return this.client.request('POST', `/admin/users/${seg(userId)}/revoke-sessions`, { ...o, body: {} });
  }
  /** Mails a password reset link. */
  passwordReset(userId: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('POST', `/admin/users/${seg(userId)}/password-reset`, { ...o, body: {} });
  }
  /** Erases the user's personal data (cannot be undone). */
  anonymise(userId: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('POST', `/admin/users/${seg(userId)}/anonymise`, { ...o, body: {} });
  }
  apiKeys(userId: string, query: PageQuery = {}, o: CallOptions = {}): Promise<Page<ApiKey>> {
    return this.client.request('GET', `/admin/users/${seg(userId)}/api-keys`, { ...o, query });
  }
}

/** `client.admin.apiKeys`. */
export class AdminApiKeys extends Resource {
  revoke(keyId: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/admin/api-keys/${seg(keyId)}`, o);
  }
}

/** `client.admin.invites`. */
export class AdminInvites extends Resource {
  list(query: PageQuery = {}, o: CallOptions = {}): Promise<Page<Invite>> {
    return this.client.request('GET', '/admin/invites', { ...o, query });
  }
  create(body: CreateInviteRequest, o: CallOptions = {}): Promise<CreatedInvite> {
    return this.client.request('POST', '/admin/invites', { ...o, body });
  }
  retrieve(inviteId: string, o: CallOptions = {}): Promise<Invite & JsonObject> {
    return this.client.request('GET', `/admin/invites/${seg(inviteId)}`, o);
  }
  revoke(inviteId: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/admin/invites/${seg(inviteId)}`, o);
  }
}

/** `client.admin.waitlist`. */
export class AdminWaitlist extends Resource {
  list(query: PageQuery = {}, o: CallOptions = {}): Promise<Page<WaitlistEntry>> {
    return this.client.request('GET', '/admin/waitlist', { ...o, query });
  }
  approve(id: string, body: WaitlistDecisionRequest = {}, o: CallOptions = {}): Promise<WaitlistEntry> {
    return this.client.request('POST', `/admin/waitlist/${seg(id)}/approve`, { ...o, body });
  }
  deny(id: string, body: WaitlistDecisionRequest = {}, o: CallOptions = {}): Promise<WaitlistEntry> {
    return this.client.request('POST', `/admin/waitlist/${seg(id)}/deny`, { ...o, body });
  }
}

/** `client.admin.models`: registered models and their runtime state. */
export class AdminModels extends Resource {
  list(query: Query = {}, o: CallOptions = {}): Promise<List<AdminModel>> {
    return this.client.request('GET', '/admin/models', { ...o, query });
  }
  create(body: JsonObject, o: CallOptions = {}): Promise<AdminModel> {
    return this.client.request('POST', '/admin/models', { ...o, body });
  }
  retrieve(modelId: string, o: CallOptions = {}): Promise<AdminModel> {
    return this.client.request('GET', `/admin/models/${seg(modelId)}`, o);
  }
  update(modelId: string, body: UpdateModelRequest, o: CallOptions = {}): Promise<AdminModel> {
    return this.client.request('PATCH', `/admin/models/${seg(modelId)}`, { ...o, body });
  }
  delete(modelId: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/admin/models/${seg(modelId)}`, o);
  }
  load(modelId: string, o: CallOptions = {}): Promise<AdminModel> {
    return this.client.request('POST', `/admin/models/${seg(modelId)}/load`, { ...o, body: {} });
  }
  unload(modelId: string, body: { force?: boolean } = {}, o: CallOptions = {}): Promise<AdminModel> {
    return this.client.request('POST', `/admin/models/${seg(modelId)}/unload`, { ...o, body });
  }
}

/** `client.admin.aliases`: model aliases. */
export class AdminAliases extends Resource {
  list(o: CallOptions = {}): Promise<List<ModelAlias>> {
    return this.client.request('GET', '/admin/model-aliases', o);
  }
  /** Creates or retargets an alias. */
  set(alias: string, model: string, o: CallOptions = {}): Promise<ModelAlias> {
    return this.client.request('PUT', `/admin/model-aliases/${seg(alias)}`, { ...o, body: { model } });
  }
  delete(alias: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/admin/model-aliases/${seg(alias)}`, o);
  }
}

/** `client.admin.plans`: plans and their quotas. */
export class AdminPlans extends Resource {
  list(o: CallOptions = {}): Promise<List<Plan>> {
    return this.client.request('GET', '/admin/plans', o);
  }
  create(body: JsonObject, o: CallOptions = {}): Promise<Plan> {
    return this.client.request('POST', '/admin/plans', { ...o, body });
  }
  retrieve(planId: string, o: CallOptions = {}): Promise<Plan> {
    return this.client.request('GET', `/admin/plans/${seg(planId)}`, o);
  }
  update(planId: string, body: JsonObject, o: CallOptions = {}): Promise<Plan> {
    return this.client.request('PATCH', `/admin/plans/${seg(planId)}`, { ...o, body });
  }
  delete(planId: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/admin/plans/${seg(planId)}`, o);
  }
}

/** `client.admin.flags`: every flag, overrides, rules and history. */
export class AdminFlags extends Resource {
  list(query: { prefix?: string } = {}, o: CallOptions = {}): Promise<List<FlagView>> {
    return this.client.request('GET', '/admin/flags', { ...o, query });
  }
  retrieve(key: string, o: CallOptions = {}): Promise<FlagView & { rules?: FlagRule[] }> {
    return this.client.request('GET', `/admin/flags/${seg(key)}`, o);
  }
  setOverride(key: string, body: SetOverrideRequest, o: CallOptions = {}): Promise<FlagView> {
    return this.client.request('PUT', `/admin/flags/${seg(key)}/override`, { ...o, body });
  }
  clearOverride(key: string, o: CallOptions = {}): Promise<FlagView> {
    return this.client.request('DELETE', `/admin/flags/${seg(key)}/override`, o);
  }
  /** How a flag resolves, optionally for one user (`usr_…` or email). */
  explain(key: string, query: { user?: string } = {}, o: CallOptions = {}): Promise<FlagExplanation> {
    return this.client.request('GET', `/admin/flags/${seg(key)}/explain`, { ...o, query });
  }
  createRule(key: string, body: RuleRequest, o: CallOptions = {}): Promise<FlagRule> {
    return this.client.request('POST', `/admin/flags/${seg(key)}/rules`, { ...o, body });
  }
  updateRule(key: string, ruleId: string, body: Partial<RuleRequest>, o: CallOptions = {}): Promise<FlagRule> {
    return this.client.request('PATCH', `/admin/flags/${seg(key)}/rules/${seg(ruleId)}`, { ...o, body });
  }
  deleteRule(key: string, ruleId: string, o: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/admin/flags/${seg(key)}/rules/${seg(ruleId)}`, o);
  }
  history(key: string, query: PageQuery = {}, o: CallOptions = {}): Promise<Page<AuditEntry>> {
    return this.client.request('GET', `/admin/flags/${seg(key)}/history`, { ...o, query });
  }
}

/** `client.admin.usage`: usage totals and single requests. */
export class AdminUsage extends Resource {
  /** Totals by `group_by` (`day`, `user`, `model`, `api_key`), `from`/`to` in Unix seconds. */
  summary(query: Query = {}, o: CallOptions = {}): Promise<Page<UsageBucket>> {
    return this.client.request('GET', '/admin/usage', { ...o, query });
  }
  /** Single requests (filters `user`, `model`, `status`, `from`, `to`, pagination). */
  events(query: PageQuery = {}, o: CallOptions = {}): Promise<Page<UsageEvent>> {
    return this.client.request('GET', '/admin/usage/events', { ...o, query });
  }
}

/** `client.admin.catalog`: Hugging Face search and install, Ollama import. */
export class AdminCatalog extends Resource {
  curated(o: CallOptions = {}): Promise<List<JsonObject>> {
    return this.client.request('GET', '/admin/catalog/curated', o);
  }
  search(query: { q: string; limit?: number }, o: CallOptions = {}): Promise<List<JsonObject>> {
    return this.client.request('GET', '/admin/catalog/search', { ...o, query });
  }
  repoFiles(owner: string, repo: string, query: Query = {}, o: CallOptions = {}): Promise<JsonObject> {
    return this.client.request('GET', `/admin/catalog/repos/${seg(owner)}/${seg(repo)}/files`, { ...o, query });
  }
  /** Starts a download; `accept_license: true` is required. */
  createDownload(body: JsonObject, o: CallOptions = {}): Promise<JsonObject> {
    return this.client.request('POST', '/admin/catalog/downloads', { ...o, body });
  }
  listDownloads(query: PageQuery = {}, o: CallOptions = {}): Promise<Page<JsonObject>> {
    return this.client.request('GET', '/admin/catalog/downloads', { ...o, query });
  }
  retrieveDownload(id: string, o: CallOptions = {}): Promise<JsonObject> {
    return this.client.request('GET', `/admin/catalog/downloads/${seg(id)}`, o);
  }
  cancelDownload(id: string, o: CallOptions = {}): Promise<JsonObject> {
    return this.client.request('DELETE', `/admin/catalog/downloads/${seg(id)}`, o);
  }
  ollama(o: CallOptions = {}): Promise<List<JsonObject> & { dir_found: boolean }> {
    return this.client.request('GET', '/admin/catalog/ollama', o);
  }
  ollamaImport(body: JsonObject, o: CallOptions = {}): Promise<JsonObject> {
    return this.client.request('POST', '/admin/catalog/ollama/import', { ...o, body });
  }
}

/** `client.admin`. */
export class Admin extends Resource {
  readonly users = new AdminUsers(this.client);
  readonly apiKeys = new AdminApiKeys(this.client);
  readonly invites = new AdminInvites(this.client);
  readonly waitlist = new AdminWaitlist(this.client);
  readonly models = new AdminModels(this.client);
  readonly aliases = new AdminAliases(this.client);
  readonly plans = new AdminPlans(this.client);
  readonly flags = new AdminFlags(this.client);
  readonly usage = new AdminUsage(this.client);
  readonly catalog = new AdminCatalog(this.client);

  /** `GET /admin/audit`. */
  audit(query: PageQuery = {}, o: CallOptions = {}): Promise<Page<AuditEntry>> {
    return this.client.request('GET', '/admin/audit', { ...o, query });
  }
  /** `GET /admin/stats`. */
  stats(o: CallOptions = {}): Promise<AdminStats> {
    return this.client.request('GET', '/admin/stats', o);
  }
}
