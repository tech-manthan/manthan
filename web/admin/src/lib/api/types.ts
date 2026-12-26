// Request and response types, hand-written from docs/specs/api.md (the API contract) and the
// Rust types in `manthan-protocol`. Kept in one file with the same names as the Rust types so it
// can later be replaced by types generated from `/openapi.json` (`npm run gen:api`).

/** Unix seconds. */
export type Unix = number;

export type Role = 'admin' | 'member';
export type UserStatus = 'active' | 'disabled';
export type Priority = 'interactive' | 'agent' | 'batch';
export type SignupMode = 'open' | 'approval' | 'invite_only' | 'closed';
export type ApiKeyScope = 'inference' | 'flags:read' | 'me:read';

export interface ListPage<T> {
  object: 'list';
  data: T[];
  has_more?: boolean;
  last_id?: string | null;
}

export interface ApiErrorBody {
  error: { message: string; type: string; code: string | null; param: string | null };
}

export interface TokenTotals {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
}

export interface Plan {
  id: string;
  name: string;
  display_name: string;
  rpm: number;
  tokens_per_day: number;
  concurrent_streams: number;
  max_context: number;
  max_output_tokens: number;
  allowed_models: string[];
  priority_max: Priority;
  description?: string;
  builtin?: boolean;
  users_count?: number;
  created_at?: Unix;
  updated_at?: Unix;
}

export interface User {
  id: string;
  object: 'user';
  email: string;
  display_name: string;
  role: Role;
  status: UserStatus;
  email_verified: boolean;
  plan: Plan;
  usage_today: TokenTotals;
  created_at: Unix;
  last_login_at: Unix | null;
  prompt_logging: boolean;
}

export interface AdminUser extends User {
  signup_source: string;
  invited_by: string | null;
  deleted_at: Unix | null;
  updated_at: Unix;
  active_api_keys: number;
}

export interface CreateUserRequest {
  email: string;
  display_name?: string;
  role: Role;
  plan?: string;
  password?: string;
  send_reset_link?: boolean;
  email_verified?: boolean;
}

export interface TokenResponse {
  token_type: 'Bearer';
  access_token: string;
  expires_in: number;
  refresh_token?: string;
  csrf_token?: string;
  user: User;
}

export interface AuthConfig {
  signup_mode: SignupMode;
  invites_enabled: boolean;
  waitlist_enabled: boolean;
  password_login: boolean;
  email_verification_required: boolean;
  password_min_length: number;
  password_max_length: number;
  /**
   * `provider` is what sign-up requires (`off` | `turnstile`). `site_key` and `script_url` are
   * set whenever a captcha is configured, because a login may ask for one too.
   */
  captcha: { provider: string; site_key: string | null; script_url?: string | null };
  device_flow: boolean;
  /**
   * The white-label theme (`ui.theme.*`); absent while every theme flag keeps its default. Untrusted:
   * always passed through `parseTheme`.
   */
  theme?: unknown;
}

/** `GET /public/info`: what the public front page shows (api.md § Public info). */
export interface PublicModel {
  id: string;
  capabilities: string[];
  /** `ready` | `loading` | `unloaded` | `error`. */
  state: string;
}

export interface PublicInfo {
  object: 'public_info';
  description: string;
  signup_mode: SignupMode;
  waitlist_enabled: boolean;
  base_url: string;
  docs_enabled: boolean;
  show_powered_by: boolean;
  /** Absent while `ui.front_page.show_models` is off. */
  models?: PublicModel[];
}

export interface ApiKey {
  id: string;
  object: 'api_key';
  name: string;
  prefix: string;
  scopes: ApiKeyScope[];
  priority: Priority;
  created_at: Unix;
  expires_at: Unix | null;
  last_used_at: Unix | null;
  revoked_at: Unix | null;
}

export interface CreatedApiKey extends ApiKey {
  key: string;
}

export interface CreateApiKeyRequest {
  name: string;
  scopes?: ApiKeyScope[];
  expires_in_days?: number;
  priority?: Priority;
  current_password?: string;
}

export type InviteStatus = 'active' | 'expired' | 'used_up' | 'revoked';

export interface Invite {
  id: string;
  object: 'invite';
  code_hint: string;
  role: Role;
  plan: string;
  max_uses: number;
  uses_count: number;
  email: string | null;
  note: string;
  source: string;
  created_by: string | null;
  created_at: Unix;
  expires_at: Unix | null;
  revoked_at: Unix | null;
  status: InviteStatus;
}

export interface CreatedInvite extends Invite {
  code: string;
  url: string;
}

export interface CreateInviteRequest {
  role?: Role;
  plan?: string;
  max_uses?: number;
  expires_in?: string;
  email?: string;
  note?: string;
}

export type WaitlistStatus = 'pending' | 'approved' | 'denied';

export interface WaitlistEntry {
  id: string;
  object: 'waitlist_entry';
  email: string;
  display_name: string;
  message: string;
  status: WaitlistStatus;
  created_at: Unix;
  decided_at: Unix | null;
  decided_by: string | null;
  decision_note: string | null;
  invite_id: string | null;
}

export interface DeviceLookup {
  user_code: string;
  client_id: string;
  status: string;
  ip: string;
  created_at: Unix;
  expires_at: Unix;
}

export type ModelState = 'unloaded' | 'loading' | 'ready' | 'unloading' | 'error' | 'disabled';
export type LoadMode = 'always' | 'on_demand';

export interface AdminModel {
  id: string;
  object: 'model';
  name: string;
  display_name: string;
  source: 'config' | 'admin' | string;
  backend: string;
  capabilities: string[];
  path: string | null;
  mmproj_path: string | null;
  url: string | null;
  ctx_size: number;
  parallel: number;
  max_output_tokens: number;
  memory_estimate_mb: number | null;
  aliases: string[];
  owned_by: string;
  effective: {
    enabled: boolean;
    allowed_plans: string[];
    load_mode: LoadMode | string;
    idle_unload: string;
    max_context: number;
  };
  runtime: {
    state: ModelState;
    slots_total: number;
    slots_busy: number;
    queue_depth: number;
    loaded_at: Unix | null;
    last_error: string | null;
  };
  created_at: Unix;
  updated_at: Unix;
}

export type FlagType = 'bool' | 'int' | 'enum' | 'string' | 'duration' | 'list' | 'json';
export type FlagLayer = 'default' | 'file' | 'env' | 'override' | 'rule';
export type FlagScope = 'global' | 'role' | 'plan' | 'user' | 'percent';
export type Json = null | boolean | number | string | Json[] | { [k: string]: Json };

export interface FlagView {
  key: string;
  type: FlagType;
  allowed?: string[];
  default: Json;
  value: Json;
  source: FlagLayer;
  override: { value: Json; note: string; updated_by: string | null; updated_at: Unix } | null;
  scopes: FlagScope[];
  client_visible: boolean;
  restart_required: boolean;
  pending_restart: boolean;
  description: string;
  rules?: FlagRule[];
}

export interface RuleMatch {
  users?: string[];
  roles?: Role[];
  plans?: string[];
  percent?: number;
}

export interface FlagRule {
  id: string;
  flag: string;
  priority: number;
  match: RuleMatch;
  value: Json;
  enabled: boolean;
  description: string;
  source: 'db' | 'file';
  created_by: string | null;
  created_at: Unix;
  updated_at: Unix;
}

export interface RuleRequest {
  match?: RuleMatch;
  value?: Json;
  priority?: number;
  enabled?: boolean;
  description?: string;
}

export interface FlagExplanation {
  key: string;
  value: Json;
  source: FlagLayer;
  rule_id: string | null;
  layers: { source: FlagLayer; value: Json }[];
}

export interface AuditEntry {
  id: string;
  occurred_at: Unix;
  actor_kind: string;
  actor_user_id: string | null;
  actor_api_key_id: string | null;
  action: string;
  target_kind: string;
  target_id: string;
  outcome: string;
  ip: string;
  user_agent: string;
  request_id: string;
  details: Json;
}

export interface AdminStats {
  models: { ready: number; loading: number; total: number };
  active_streams: number;
  queued: number;
  tokens_today: number;
  requests_today: number;
  users: { total: number; active_today: number };
  checks: Record<string, string>;
  version: string;
  uptime_s: number;
}

/** Why a mail was not delivered (api.md § EmailErrorClass). */
export type EmailErrorClass = 'connect' | 'timeout' | 'tls' | 'auth' | 'temporary' | 'rejected' | 'invalid';

/** `GET /admin/email/status` (api.md row 90). Never carries the SMTP password. */
export interface EmailStatus {
  mailer: string;
  from: string;
  reply_to?: string | null;
  host?: string | null;
  port?: number | null;
  tls?: string | null;
  authenticated: boolean;
  html: boolean;
  sent: number;
  failed: number;
  last_success_at?: number | null;
  last_failure_at?: number | null;
  last_error?: EmailErrorClass | null;
}

/** `POST /admin/email/test` (api.md row 91). */
export interface EmailTestResult {
  sent: boolean;
  to: string;
  error?: EmailErrorClass | null;
  hint?: string | null;
}

export interface PlanFields {
  display_name: string;
  description?: string;
  rpm: number;
  tokens_per_day: number;
  concurrent_streams: number;
  max_context: number;
  max_output_tokens: number;
  allowed_models?: string[];
  priority_max?: Priority;
}

export interface CreatePlanRequest extends PlanFields {
  name: string;
}

/** `POST /admin/models`. No `url`, no `openai_compat`, no `extra_args` / `api_key_env`. */
export interface CreateModelRequest {
  name: string;
  display_name?: string;
  backend: 'llama_server' | 'mock';
  capabilities: string[];
  path?: string;
  mmproj_path?: string;
  sha256?: string;
  ctx_size: number;
  parallel?: number;
  max_output_tokens: number;
  load_mode?: LoadMode;
  idle_unload?: string;
  allowed_plans?: string[];
}

export interface ModelAlias {
  alias: string;
  model: string;
  source: 'config' | 'admin' | string;
  created_at: Unix;
}

export type UsageGroupBy = 'day' | 'user' | 'model' | 'api_key' | 'org' | 'team';

export type OrgRole = 'owner' | 'admin' | 'member' | 'viewer';

/** `GET /admin/orgs`, `GET /v1/orgs/{org_id}`. */
export interface Organization {
  id: string;
  object: 'organization';
  slug: string;
  name: string;
  plan_id: string | null;
  require_mfa: boolean;
  /** 0 = no budget. */
  budget_tokens_per_month: number;
  budget_alert_percent: number;
  /** The caller's role; absent in the admin list. */
  role?: OrgRole | null;
  members_count: number;
  created_at: Unix;
  updated_at: Unix;
}

/** `POST /v1/orgs`, `POST /admin/orgs` (admins name the first owner). */
export interface CreateOrganization {
  slug: string;
  name: string;
  owner_email?: string;
}

/** `PATCH /v1/orgs/{org_id}`. */
export interface UpdateOrganization {
  slug?: string;
  name?: string;
  require_mfa?: boolean;
  /** 0 = none. */
  budget_tokens_per_month?: number;
  /** 1–100. */
  budget_alert_percent?: number;
}

export type MembershipSource = 'manual' | 'invite' | 'sso' | 'scim';

/** `GET /v1/orgs/{org_id}/members`. */
export interface OrgMember {
  user_id: string;
  object: 'org_member';
  email: string;
  display_name: string;
  role: OrgRole;
  source: MembershipSource;
  joined_at: Unix;
}

/** `GET /v1/orgs/{org_id}/teams`. */
export interface Team {
  id: string;
  object: 'team';
  org_id: string;
  slug: string;
  name: string;
  description: string;
  members_count: number;
  /** Set when the team is managed over SCIM. */
  external_id?: string | null;
  created_at: Unix;
}

/** `GET /v1/orgs/{org_id}/teams/{team_id}/members`. */
export interface TeamMember {
  user_id: string;
  object: 'team_member';
  email: string;
  display_name: string;
  source: MembershipSource;
  added_at: Unix;
}

/** `GET /v1/orgs/{org_id}/scim-tokens`. */
export interface ScimToken {
  id: string;
  object: 'scim_token';
  name: string;
  /** First characters, to recognise it. */
  prefix: string;
  created_at: Unix;
  last_used_at?: Unix | null;
}

/** 201 from `POST /v1/orgs/{org_id}/scim-tokens`: the secret is shown only now. */
export interface CreatedScimToken {
  token: string;
  scim_token: ScimToken;
}

export interface UsageBucket {
  bucket: string;
  requests: number;
  prompt_tokens: number;
  completion_tokens: number;
  errors: number;
  cancelled: number;
  rejected: number;
}

export interface UsageEvent {
  id: string;
  request_id: string;
  user_id: string | null;
  api_key_id: string | null;
  model: string;
  requested_model: string;
  endpoint: string;
  stream: boolean;
  priority: Priority;
  status: string;
  error_code: string | null;
  prompt_tokens: number;
  completion_tokens: number;
  cached_tokens: number;
  queue_ms: number;
  ttft_ms: number | null;
  duration_ms: number;
  created_at: Unix;
}

// Model catalog (api.md § Model catalog, rows 80–88).

/** `false`, `"auto"` or `"manual"`, as Hugging Face reports it. */
export type Gated = false | 'auto' | 'manual';

export interface CatalogModel {
  id: string;
  object: 'catalog_model';
  author: string | null;
  downloads: number;
  likes: number;
  gated: Gated;
  license: string | null;
  tags: string[];
  last_modified: string | null;
}

export interface CuratedModel {
  object: 'curated_model';
  repo: string;
  file: string;
  name: string;
  display_name: string;
  description: string;
  capabilities: string[];
  license: string | null;
  size_mb: number;
}

export interface CatalogVariant {
  id: string;
  files: string[];
  quantization: string | null;
  size: number;
  sha256: string[];
  shards: number;
  memory_estimate_mb: number;
  fits: boolean;
  complete: boolean;
}

export interface CatalogProjector {
  path: string;
  size: number;
  sha256: string;
  quantization: string | null;
}

export interface CatalogRepo {
  object: 'catalog_repo';
  repo: string;
  revision: string;
  sha: string;
  gated: Gated;
  license: string | null;
  license_name: string | null;
  license_link: string | null;
  memory_budget_mb: number;
  ctx_size: number;
  variants: CatalogVariant[];
  mmproj: CatalogProjector[];
  other_files: number;
}

export type DownloadStatus = 'queued' | 'running' | 'verifying' | 'registering' | 'done' | 'failed' | 'cancelled';

export interface DownloadFile {
  path: string;
  size: number;
  sha256: string;
  target: string;
  kind: 'model' | 'mmproj';
}

export interface Download {
  id: string;
  object: 'model_download';
  source: 'huggingface' | 'ollama';
  repo: string;
  revision: string;
  files: DownloadFile[];
  model_name: string;
  status: DownloadStatus;
  bytes_total: number;
  bytes_done: number;
  error: { code: string; message: string } | null;
  license: string | null;
  license_accepted: boolean;
  load: boolean;
  model_id: string | null;
  created_by: string | null;
  created_at: Unix;
  updated_at: Unix;
  finished_at: Unix | null;
}

/** The registration fields shared by rows 83 and 88. */
export interface InstallFields {
  name: string;
  display_name?: string;
  capabilities?: string[];
  ctx_size?: number;
  parallel?: number;
  max_output_tokens?: number;
  accept_license: boolean;
  load?: boolean;
}

export interface DownloadRequest extends InstallFields {
  repo: string;
  revision?: string;
  files: string[];
  mmproj?: string;
}

export interface OllamaImportRequest extends InstallFields {
  ollama_name: string;
  tag?: string;
}

export interface OllamaLayer {
  size: number;
  digest: string;
}

export interface OllamaModel {
  object: 'ollama_model';
  ollama_name: string;
  tag: string;
  namespace: string;
  size: number;
  digest: string | null;
  projector: OllamaLayer | null;
  license: string | null;
  format: string | null;
  gguf_version: number | null;
  architecture: string | null;
  compatible: boolean;
  note: string | null;
}

export interface OllamaListing {
  object: 'list';
  dir_found: boolean;
  data: OllamaModel[];
}

// Sign-in methods (docs/specs/api.md rows 93–119; Rust `manthan_protocol::manthan::signin`).

export type ProviderKind = 'oidc' | 'oauth' | 'saml' | 'ldap';
export type ProviderPreset = 'google' | 'github' | 'microsoft' | 'apple' | 'gitlab' | 'keycloak' | 'zitadel' | 'authentik' | 'entra';
export type MfaMethod = 'totp' | 'recovery_code' | 'passkey';

export interface SignInProvider {
  slug: string;
  kind: ProviderKind;
  display_name: string;
  preset?: ProviderPreset | null;
}

/** `GET /auth/providers`: what the sign-in page offers. */
export interface SignInMethods {
  object: 'sign_in_methods';
  password: boolean;
  passkey: boolean;
  magic_link: boolean;
  email_code: boolean;
  providers: SignInProvider[];
}

/** 202 from a sign-in route: a second step is due. */
export interface MfaRequired {
  status: 'mfa_required';
  challenge_id: string;
  methods: MfaMethod[];
  expires_at: Unix;
  /** The account must turn on an authenticator app before it can finish signing in. */
  setup_required?: boolean;
}

export interface TotpSetup {
  secret: string;
  otpauth_uri: string;
  digits: number;
  period: number;
}

export interface RecoveryCodes {
  codes: string[];
}

export interface PasskeyOptions {
  challenge_id: string;
  public_key: Record<string, unknown>;
}

export interface Passkey {
  id: string;
  object: 'passkey';
  name: string;
  backup_eligible: boolean;
  transports: string[];
  created_at: Unix;
  last_used_at?: Unix | null;
  /** Made for an earlier address of this server: it no longer works and should be added again. */
  outdated?: boolean;
}

export interface EmailLoginStarted {
  status: 'sent';
  challenge_id?: string | null;
}

export interface LinkedIdentity {
  id: string;
  object: 'identity';
  provider: string;
  provider_name: string;
  kind: ProviderKind;
  email: string;
  created_at: Unix;
  last_login_at?: Unix | null;
}

export interface IdentityProvider {
  id: string;
  object: 'identity_provider';
  slug: string;
  kind: ProviderKind;
  preset?: ProviderPreset | null;
  display_name: string;
  org_id?: string | null;
  enabled: boolean;
  /** `config` (read-only here except `enabled`) or `admin`. */
  source: 'config' | 'admin';
  settings: Record<string, unknown>;
  has_secret: boolean;
  jit_provisioning: boolean;
  created_at: Unix;
  updated_at: Unix;
}

export interface CreateIdentityProvider {
  slug: string;
  kind: ProviderKind;
  preset?: ProviderPreset;
  display_name: string;
  settings: Record<string, unknown>;
  secret?: string;
  enabled: boolean;
  jit_provisioning: boolean;
}

export interface UpdateIdentityProvider {
  display_name?: string;
  enabled?: boolean;
  settings?: Record<string, unknown>;
  secret?: string;
  clear_secret?: boolean;
  jit_provisioning?: boolean;
}

export type ReportTarget = 'conversation' | 'message' | 'share_link' | 'user';
export type ReportReason = 'spam' | 'harassment' | 'illegal' | 'sexual' | 'other';
export type ReportStatus = 'open' | 'resolved' | 'dismissed';
export type ReportAction = 'none' | 'revoke_share' | 'disable_user';

/** An abuse report (`GET /admin/reports`). Times are Unix seconds. */
export interface Report {
  id: string;
  object: 'report';
  /** Who filed it; null once that account was erased. */
  reporter_id?: string | null;
  target_kind: ReportTarget;
  target_id: string;
  reason: ReportReason;
  details: string;
  status: ReportStatus;
  action: ReportAction;
  note?: string | null;
  created_at: number;
  decided_at?: number | null;
  decided_by?: string | null;
  /** The person behind the target, while it exists. */
  target_user_id?: string | null;
  /** A short text of the target; absent once it is gone. */
  excerpt?: string | null;
}

/** `POST /admin/reports/{report_id}/resolve`. */
export interface ResolveReport {
  status: 'resolved' | 'dismissed';
  action?: ReportAction;
  note?: string;
}

/** One inference worker (`GET /admin/workers`). Times are Unix seconds. */
export interface Worker {
  id: string;
  object: 'worker';
  name: string;
  engine: 'llama_server' | 'vllm' | 'sglang';
  base_url: string;
  status: 'ready' | 'draining' | 'down';
  models: string[];
  /** Requests running at the last heartbeat. */
  active: number;
  /** Requests waiting inside the engine at the last heartbeat. */
  queued: number;
  /** KV cache in use at the last heartbeat, 0–1. */
  kv_cache_usage: number | null;
  loras: string[];
  /** Ready and heard from recently: gets requests. */
  routable: boolean;
  version: string | null;
  registered_at: number;
  last_seen_at: number | null;
}

/** A remote MCP server whose tools the web chat may use. Its secret is never returned. */
export type ConnectorAuth = 'none' | 'bearer' | 'oauth_client_credentials';

export interface ConnectorOauth {
  token_url: string;
  client_id: string;
  scope?: string;
}

export interface ConnectorTool {
  name: string;
  description: string;
  input_schema: unknown;
  read_only_hint?: boolean | null;
  destructive_hint?: boolean | null;
}

export interface Connector {
  id: string;
  object: 'connector';
  name: string;
  title: string;
  url: string;
  enabled: boolean;
  auth: ConnectorAuth;
  has_secret: boolean;
  oauth?: ConnectorOauth | null;
  allowed_plans: string[];
  allowed_roles: Role[];
  read_only_tools: string[];
  log_arguments: boolean;
  tools: ConnectorTool[];
  tools_checked_at: number | null;
  created_at: number;
  updated_at: number;
}

export interface CreateConnector {
  name: string;
  title?: string;
  url: string;
  enabled?: boolean;
  auth?: ConnectorAuth;
  secret?: string;
  oauth?: ConnectorOauth;
  allowed_plans?: string[];
  allowed_roles?: Role[];
  read_only_tools?: string[];
  log_arguments?: boolean;
}

export type UpdateConnector = Partial<CreateConnector>;

export interface ConnectorTest {
  object: 'connector.test';
  ok: boolean;
  error?: string | null;
  server_name?: string | null;
  connector: Connector;
}
