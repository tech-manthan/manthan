// Typed functions for the routes the SPA uses, one per row of docs/specs/api.md.
// Paths are copied from the spec's endpoint index (numbers in comments).
import { api, type ApiClient, type Query } from './client';
import type { Mode } from '@manthan/theme';

/** `GET /v1/me/preferences`. */
export interface Preferences {
  object: 'preferences';
  /** Null until the person chooses. */
  theme: Mode | null;
}
import type {
  AdminModel, AdminStats, EmailStatus, EmailTestResult, CatalogModel, CatalogRepo, CuratedModel, Download, DownloadRequest, DownloadStatus,
  OllamaImportRequest, OllamaListing, AdminUser, ApiKey, AuditEntry, AuthConfig, CreateApiKeyRequest,
  CreatedApiKey, CreatedInvite, CreateModelRequest, CreatePlanRequest, CreateUserRequest, ModelAlias, PlanFields,
  UsageBucket, UsageEvent, UsageGroupBy, Organization, CreateInviteRequest, DeviceLookup, FlagExplanation, FlagRule,
  FlagView, Invite, Json, ListPage, LoadMode, Plan, PublicInfo, Role, RuleRequest, TokenResponse, User, UserStatus,
  WaitlistEntry, SignInMethods, TotpSetup, RecoveryCodes, PasskeyOptions, Passkey, EmailLoginStarted,
  LinkedIdentity, IdentityProvider, CreateIdentityProvider, UpdateIdentityProvider, Worker,
  Connector, CreateConnector, UpdateConnector, ConnectorTest,
  CreateOrganization, UpdateOrganization, OrgMember, OrgRole, Team, TeamMember, ScimToken, CreatedScimToken,
  Report, ResolveReport,
} from './types';

/**
 * One path segment. encodeURIComponent leaves `.` alone, so an empty or dot-only id would
 * change the path (`/admin/users/..`); those are refused before any request.
 */
export function enc(segment: string): string {
  if (segment === '' || /^\.+$/.test(segment)) throw new Error('Invalid id in a request path.');
  return encodeURIComponent(segment);
}

/**
 * Flag keys are dot-separated segments of `a-z 0-9 _ -` (`-` appears in model names, as in
 * `models.main-chat.enabled`). Empty and dot-only segments are refused, so a key such as
 * `.` or `..` can never turn `/admin/flags/{key}` into another path.
 */
export function validFlagKey(key: string): boolean {
  return key.length <= 200 && /^[a-z0-9_-]+(\.[a-z0-9_-]+)*$/.test(key);
}

/** `/admin/flags/{key}` plus `rest`, after checking the key. */
export function flagPath(key: string, rest = ''): string {
  if (!validFlagKey(key)) throw new Error('This is not a valid flag key.');
  return `/admin/flags/${enc(key)}${rest}`;
}

/** Hugging Face repo ids: `owner/name`, each part as api.md § Model catalog (Names). */
export function validRepo(repo: string): boolean {
  const parts = repo.split('/');
  return parts.length === 2 && parts.every((p) => /^[A-Za-z0-9][A-Za-z0-9._-]{0,95}$/.test(p) && !p.includes('..'));
}

/** `/admin/catalog/repos/{owner}/{repo}/files`, after checking the repo id. */
export function repoPath(repo: string): string {
  if (!validRepo(repo)) throw new Error('A repo is owner/name, for example ggml-org/Qwen3-0.6B-GGUF.');
  const [owner = '', name = ''] = repo.split('/');
  return `/admin/catalog/repos/${enc(owner)}/${enc(name)}/files`;
}

export type Page = {
  limit?: number;
  after?: string | null;
};

export type UsageQuery = { from?: number; to?: number; group_by?: UsageGroupBy; user?: string; model?: string; org?: string; team?: string };

export type UserFilter = { q?: string; role?: string; status?: string; plan?: string; include_deleted?: boolean };

export function endpoints(c: ApiClient = api) {
  const get = <T>(path: string, query?: Query) => c.request<T>('GET', path, { query });
  const post = <T>(path: string, body?: unknown) => c.request<T>('POST', path, { body });
  const patch = <T>(path: string, body: unknown) => c.request<T>('PATCH', path, { body });
  const put = <T>(path: string, body: unknown) => c.request<T>('PUT', path, { body });
  const del = (path: string) => c.request<void>('DELETE', path);
  const pub = <T>(path: string, body: unknown) => c.request<T>('POST', path, { body, auth: false });

  return {
    // Health (1): public liveness, for the "Online" lamp on the sign-in pages.
    health: () => c.request<{ status: string }>('GET', '/healthz', { auth: false }),
    // Readiness (2): 503 `not_ready` while a check fails.
    ready: () => c.request<{ status: string }>('GET', '/readyz', { auth: false }),
    // Public info (92): the front page's data; no sign-in.
    publicInfo: () => c.request<PublicInfo>('GET', '/public/info', { auth: false }),

    // Auth (20–34)
    authConfig: () => c.request<AuthConfig>('GET', '/auth/config', { auth: false }),
    signup: (body: { email: string; password: string; display_name?: string; invite_code?: string; captcha_token?: string }) =>
      pub<TokenResponse | { status: 'waitlisted' | 'check_email' }>('/auth/signup', { ...body, token_delivery: 'cookie' }),
    verifyEmail: (token: string) => pub<{ email_verified: boolean }>('/auth/verify-email', { token }),
    resendVerification: () => post<Record<string, never>>('/auth/verify-email/resend'),
    forgotPassword: (email: string) => pub<Record<string, never>>('/auth/password/forgot', { email }),
    resetPassword: (token: string, new_password: string) =>
      pub<Record<string, never>>('/auth/password/reset', { token, new_password }),
    changePassword: (body: { current_password: string; new_password: string; revoke_api_keys: boolean }) =>
      post<Record<string, never>>('/auth/password/change', body),
    joinWaitlist: (body: { email: string; display_name?: string; message?: string; captcha_token?: string }) =>
      pub<{ status: 'waitlisted' }>('/auth/waitlist', body),
    deviceLookup: (user_code: string) => get<DeviceLookup>('/auth/device/lookup', { user_code }),
    deviceDecide: (user_code: string, decision: 'approve' | 'deny') =>
      post<{ status: string }>('/auth/device/approve', { user_code, decision }),

    // OpenAI-compatible model list (10): the models this caller's plan may use.
    myModels: () => get<{ object: 'list'; data: { id: string; object: string; owned_by?: string }[] }>('/v1/models'),

    // Client-visible flags (12), evaluated for the caller.
    clientFlags: () => get<{ object: 'flags'; etag: string; flags: Record<string, unknown> }>('/v1/flags'),

    // Me (13–19)
    me: () => get<User>('/v1/me'),
    /** The person's own choices, kept with the account: the light, dark or system theme. */
    preferences: () => get<Preferences>('/v1/me/preferences'),
    updatePreferences: (body: Partial<Pick<Preferences, 'theme'>>) => patch<Preferences>('/v1/me/preferences', body),
    myKeys: (p: Page = {}) => get<ListPage<ApiKey>>('/v1/me/api-keys', { ...p }),
    createKey: (body: CreateApiKeyRequest) => post<CreatedApiKey>('/v1/me/api-keys', body),
    revokeKey: (id: string) => del(`/v1/me/api-keys/${enc(id)}`),
    myInvites: (p: Page = {}) => get<ListPage<Invite>>('/v1/me/invites', { ...p }),
    createMyInvite: (body: CreateInviteRequest) => post<CreatedInvite>('/v1/me/invites', body),
    revokeMyInvite: (id: string) => del(`/v1/me/invites/${enc(id)}`),
    /** Everything the server keeps that is the caller's own, as one JSON document (flag `features.account_export`). */
    exportMyData: () => post<Record<string, unknown>>('/v1/me/export', {}),
    /** Deletes and erases the caller's account (flag `features.account_delete`). */
    deleteMyAccount: (body: { confirm: string; current_password?: string }) => post<null>('/v1/me/delete', body),

    // Admin: users (35–43)
    users: (q: UserFilter & Page = {}) => get<ListPage<AdminUser>>('/admin/users', q),
    createUser: (body: CreateUserRequest) => post<AdminUser>('/admin/users', body),
    deleteUser: (id: string) => del(`/admin/users/${enc(id)}`),
    updateUser: (
      id: string,
      body: Partial<{ display_name: string; role: Role; plan: string; status: UserStatus; email_verified: boolean }>,
    ) => patch<AdminUser>(`/admin/users/${enc(id)}`, body),
    revokeSessions: (id: string) => post<{ revoked: number }>(`/admin/users/${enc(id)}/revoke-sessions`),
    sendPasswordReset: (id: string) => post<unknown>(`/admin/users/${enc(id)}/password-reset`),
    userKeys: (id: string, p: Page = {}) => get<ListPage<ApiKey>>(`/admin/users/${enc(id)}/api-keys`, { ...p }),
    adminRevokeKey: (id: string) => del(`/admin/api-keys/${enc(id)}`),
    anonymiseUser: (id: string) => post<void>(`/admin/users/${enc(id)}/anonymise`),

    // Admin: invites (44–47)
    invites: (q: { status?: string } & Page = {}) => get<ListPage<Invite>>('/admin/invites', q),
    createInvite: (body: CreateInviteRequest) => post<CreatedInvite>('/admin/invites', body),
    revokeInvite: (id: string) => del(`/admin/invites/${enc(id)}`),

    // Admin: waitlist (48–50)
    waitlist: (q: { status?: string } & Page = {}) => get<ListPage<WaitlistEntry>>('/admin/waitlist', q),
    approveWaitlist: (id: string, body: { plan?: string; role?: Role; note?: string; expires_in?: string }) =>
      post<WaitlistEntry>(`/admin/waitlist/${enc(id)}/approve`, body),
    denyWaitlist: (id: string, note: string) => post<WaitlistEntry>(`/admin/waitlist/${enc(id)}/deny`, { note }),

    // Admin: model catalog (80–88)
    catalogCurated: () => get<ListPage<CuratedModel>>('/admin/catalog/curated'),
    catalogSearch: (q: string, limit?: number) => get<ListPage<CatalogModel>>('/admin/catalog/search', { q, limit }),
    catalogFiles: (repo: string, query: { revision?: string; ctx_size?: number } = {}) =>
      get<CatalogRepo>(repoPath(repo), { ...query }),
    startDownload: (body: DownloadRequest) => post<Download>('/admin/catalog/downloads', body),
    downloads: (p: Page & { status?: DownloadStatus } = {}) => get<ListPage<Download>>('/admin/catalog/downloads', { ...p }),
    download: (id: string) => get<Download>(`/admin/catalog/downloads/${enc(id)}`),
    cancelDownload: (id: string) => c.request<Download>('DELETE', `/admin/catalog/downloads/${enc(id)}`),
    ollamaModels: () => get<OllamaListing>('/admin/catalog/ollama'),
    importOllama: (body: OllamaImportRequest) => post<Download>('/admin/catalog/ollama/import', body),

    // Admin: models (51–57)
    models: () => get<ListPage<AdminModel>>('/admin/models'),
    updateModel: (id: string, body: { enabled?: boolean; load_mode?: LoadMode; idle_unload?: string }) => patch<AdminModel>(`/admin/models/${enc(id)}`, body),
    loadModel: (id: string) => post<AdminModel>(`/admin/models/${enc(id)}/load`),
    unloadModel: (id: string, force: boolean) => post<AdminModel>(`/admin/models/${enc(id)}/unload`, { force }),

    createModel: (body: CreateModelRequest) => post<AdminModel>('/admin/models', body),
    deleteModel: (id: string) => del(`/admin/models/${enc(id)}`),
    aliases: () => get<ListPage<ModelAlias>>('/admin/model-aliases'),
    setAlias: (alias: string, model: string) => put<ModelAlias>(`/admin/model-aliases/${enc(alias)}`, { model }),
    deleteAlias: (alias: string) => del(`/admin/model-aliases/${enc(alias)}`),

    // Admin: inference workers
    workers: () => get<ListPage<Worker>>('/admin/workers'),
    removeWorker: (id: string) => del(`/admin/workers/${enc(id)}`),

    // Admin: abuse reports (199–201)
    reports: (q: { status?: string; kind?: string } & Page = {}) => get<ListPage<Report>>('/admin/reports', q),
    resolveReport: (id: string, body: ResolveReport) => post<Report>(`/admin/reports/${enc(id)}/resolve`, body),

    // Admin: plans (61–65)
    plans: () => get<ListPage<Plan>>('/admin/plans'),
    createPlan: (body: CreatePlanRequest) => post<Plan>('/admin/plans', body),
    updatePlan: (id: string, body: Partial<PlanFields>) => patch<Plan>(`/admin/plans/${enc(id)}`, body),
    deletePlan: (id: string) => del(`/admin/plans/${enc(id)}`),

    // Admin: usage (75–76)
    usage: (q: UsageQuery) => get<ListPage<UsageBucket>>('/admin/usage', q),
    usageEvents: (q: Omit<UsageQuery, 'group_by'> & { status?: string } & Page) =>
      get<ListPage<UsageEvent>>('/admin/usage/events', q),
    // Admin: organisations (140–141)
    orgs: (q: Page = {}) => get<ListPage<Organization>>('/admin/orgs', q),
    adminCreateOrg: (body: CreateOrganization) => post<Organization>('/admin/orgs', body),

    // Organisations, as a member (120–135, 137–139). The caller's role in the org decides.
    myOrgs: () => get<ListPage<Organization>>('/v1/orgs'),
    createOrg: (body: CreateOrganization) => post<Organization>('/v1/orgs', body),
    org: (id: string) => get<Organization>(`/v1/orgs/${enc(id)}`),
    updateOrg: (id: string, body: UpdateOrganization) => patch<Organization>(`/v1/orgs/${enc(id)}`, body),
    deleteOrg: (id: string) => del(`/v1/orgs/${enc(id)}`),
    orgMembers: (id: string, p: Page = {}) => get<ListPage<OrgMember>>(`/v1/orgs/${enc(id)}/members`, { ...p }),
    addOrgMember: (id: string, body: { email: string; role?: OrgRole }) => post<OrgMember>(`/v1/orgs/${enc(id)}/members`, body),
    updateOrgMember: (id: string, user: string, role: OrgRole) => patch<OrgMember>(`/v1/orgs/${enc(id)}/members/${enc(user)}`, { role }),
    removeOrgMember: (id: string, user: string) => del(`/v1/orgs/${enc(id)}/members/${enc(user)}`),
    teams: (id: string) => get<ListPage<Team>>(`/v1/orgs/${enc(id)}/teams`),
    createTeam: (id: string, body: { slug: string; name: string; description?: string }) => post<Team>(`/v1/orgs/${enc(id)}/teams`, body),
    updateTeam: (id: string, team: string, body: { slug?: string; name?: string; description?: string }) =>
      patch<Team>(`/v1/orgs/${enc(id)}/teams/${enc(team)}`, body),
    deleteTeam: (id: string, team: string) => del(`/v1/orgs/${enc(id)}/teams/${enc(team)}`),
    teamMembers: (id: string, team: string) => get<ListPage<TeamMember>>(`/v1/orgs/${enc(id)}/teams/${enc(team)}/members`),
    addTeamMember: (id: string, team: string, user_id: string) => post<void>(`/v1/orgs/${enc(id)}/teams/${enc(team)}/members`, { user_id }),
    removeTeamMember: (id: string, team: string, user: string) => del(`/v1/orgs/${enc(id)}/teams/${enc(team)}/members/${enc(user)}`),
    scimTokens: (id: string) => get<ListPage<ScimToken>>(`/v1/orgs/${enc(id)}/scim-tokens`),
    createScimToken: (id: string, name: string) => post<CreatedScimToken>(`/v1/orgs/${enc(id)}/scim-tokens`, { name }),
    revokeScimToken: (id: string, token: string) => del(`/v1/orgs/${enc(id)}/scim-tokens/${enc(token)}`),

    // Admin: flags (66–74)
    flags: (prefix?: string) => get<ListPage<FlagView>>('/admin/flags', { prefix }),
    flag: (key: string) => get<FlagView>(flagPath(key)),
    setOverride: (key: string, value: Json, note: string) =>
      put<FlagView>(flagPath(key, `/override`), { value, note }),
    clearOverride: (key: string) => c.request<FlagView>('DELETE', flagPath(key, `/override`)),
    explainFlag: (key: string, user: string) => get<FlagExplanation>(flagPath(key, `/explain`), { user }),
    createRule: (key: string, body: RuleRequest) => post<FlagRule>(flagPath(key, `/rules`), body),
    updateRule: (key: string, id: string, body: RuleRequest) =>
      patch<FlagRule>(flagPath(key, `/rules/${enc(id)}`), body),
    deleteRule: (key: string, id: string) => del(flagPath(key, `/rules/${enc(id)}`)),
    flagHistory: (key: string, p: Page = {}) => get<ListPage<AuditEntry>>(flagPath(key, `/history`), { ...p }),

    // Admin: audit and stats (77–78)
    audit: (
      q: { actor?: string; action?: string; target_kind?: string; target_id?: string; from?: number; to?: number } & Page = {},
    ) => get<ListPage<AuditEntry>>('/admin/audit', q),
    stats: () => get<AdminStats>('/admin/stats'),

    // Sign-in methods (93–114). Routes that sign in go through `c.signIn`, which keeps the
    // tokens of a 200 and hands back the 202 `mfa_required` answer.
    signInMethods: () => c.request<SignInMethods>('GET', '/auth/providers', { auth: false }),
    mfaVerify: (body: { challenge_id: string; code?: string; recovery_code?: string }) => c.signIn('/auth/mfa/verify', body),
    totpSetup: (challenge_id?: string) =>
      c.request<TotpSetup>('POST', '/auth/totp/setup', { body: challenge_id ? { challenge_id } : {}, auth: !challenge_id }),
    totpEnable: (code: string, challenge_id?: string) =>
      c.request<RecoveryCodes>('POST', '/auth/totp/enable', { body: { code, ...(challenge_id ? { challenge_id } : {}) }, auth: !challenge_id }),
    totpDisable: (body: { code?: string; current_password?: string }) => post<void>('/auth/totp/disable', body),
    regenerateRecoveryCodes: (code: string) => post<RecoveryCodes>('/auth/recovery-codes/regenerate', { code }),
    passkeyRegisterStart: () => post<PasskeyOptions>('/auth/passkeys/register/start', {}),
    passkeyRegisterFinish: (body: { challenge_id: string; name?: string; credential: unknown }) =>
      post<Passkey>('/auth/passkeys/register/finish', body),
    passkeyLoginStart: (body: { mfa_challenge_id?: string } = {}) => pub<PasskeyOptions>('/auth/passkeys/login/start', body),
    passkeyLoginFinish: (body: { challenge_id: string; credential: unknown }) => c.signIn('/auth/passkeys/login/finish', body),
    passkeys: () => get<ListPage<Passkey>>('/v1/me/passkeys'),
    renamePasskey: (id: string, name: string) => patch<Passkey>(`/v1/me/passkeys/${enc(id)}`, { name }),
    deletePasskey: (id: string) => del(`/v1/me/passkeys/${enc(id)}`),
    emailLoginStart: (body: { email: string; method: 'link' | 'code'; captcha_token?: string }) =>
      pub<EmailLoginStarted>('/auth/email-login/start', body),
    emailLoginFinish: (body: { token?: string; challenge_id?: string; code?: string }) => c.signIn('/auth/email-login/finish', body),
    ldapLogin: (provider: string, username: string, password: string) =>
      c.signIn(`/auth/ldap/${enc(provider)}/login`, { username, password }),
    identities: () => get<ListPage<LinkedIdentity>>('/v1/me/identities'),
    unlinkIdentity: (id: string) => del(`/v1/me/identities/${enc(id)}`),

    // Admin: identity providers (115–119)
    identityProviders: () => get<ListPage<IdentityProvider>>('/admin/identity-providers'),
    createIdentityProvider: (body: CreateIdentityProvider) => post<IdentityProvider>('/admin/identity-providers', body),
    updateIdentityProvider: (id: string, body: UpdateIdentityProvider) =>
      patch<IdentityProvider>(`/admin/identity-providers/${enc(id)}`, body),
    deleteIdentityProvider: (id: string) => del(`/admin/identity-providers/${enc(id)}`),

    // Admin: MCP connectors for the web chat
    connectors: () => get<ListPage<Connector>>('/admin/connectors'),
    createConnector: (body: CreateConnector) => post<Connector>('/admin/connectors', body),
    updateConnector: (id: string, body: UpdateConnector) => patch<Connector>(`/admin/connectors/${enc(id)}`, body),
    deleteConnector: (id: string) => del(`/admin/connectors/${enc(id)}`),
    testConnector: (id: string) => post<ConnectorTest>(`/admin/connectors/${enc(id)}/test`, {}),

    // Admin: email (90–91)
    emailStatus: () => get<EmailStatus>('/admin/email/status'),
    sendTestEmail: (to?: string) => post<EmailTestResult>('/admin/email/test', to ? { to } : {}),
  };
}

/** The endpoints on the app's client. */
export const ep = endpoints();
