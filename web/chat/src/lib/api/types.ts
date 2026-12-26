// Types of the API the chat uses, hand-written from docs/specs/api.md and the Rust types in
// `manthan-protocol` (same names).

/** Unix seconds. */
export type Unix = number;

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
  tokens_per_day: number;
  max_context: number;
  allowed_models: string[];
}

export interface User {
  id: string;
  object: 'user';
  email: string;
  display_name: string;
  role: 'admin' | 'member';
  plan: Plan;
  usage_today: TokenTotals;
  prompt_logging: boolean;
}

export interface TokenResponse {
  token_type: 'Bearer';
  access_token: string;
  expires_in: number;
  csrf_token?: string;
  user: User;
}

export interface MfaRequired {
  status: 'mfa_required';
}

export interface AuthConfig {
  theme?: unknown;
}

export interface ClientFlags {
  object: 'flags';
  etag: string;
  flags: Record<string, unknown>;
}

export interface Model {
  id: string;
  object: 'model';
  owned_by: string;
  manthan?: { alias_of?: string; capabilities?: string[]; max_context?: number };
}

export interface Org {
  id: string;
  name: string;
  role?: string;
}

export type ChatRole = 'system' | 'user' | 'assistant' | 'tool';
export type MessageState = 'complete' | 'streaming' | 'stopped' | 'error' | 'truncated' | 'filtered';
export type ArtifactKind = 'code' | 'document' | 'html' | 'svg' | 'diagram';
export type ShareVisibility = 'org' | 'public';

export interface Conversation {
  id: string;
  object: 'conversation';
  user_id?: string | null;
  title: string;
  model: string;
  project_id: string | null;
  org_id: string | null;
  pinned: boolean;
  archived: boolean;
  current_leaf_id: string | null;
  created_at: Unix;
  updated_at: Unix;
}

/** A content part: `text`, `file` (an attachment) or `tool` (a tool call and its result). */
export interface Part {
  type: string;
  text?: string;
  file_id?: string;
  filename?: string;
  media_type?: string;
  bytes?: number;
  id?: string;
  name?: string;
  arguments?: unknown;
  status?: string;
  summary?: string;
  /** For `reasoning` parts: seconds from the first to the last piece of thinking. */
  seconds?: number;
  /** `run_code`: the program's output and the files it wrote. */
  language?: string;
  exit_code?: number | null;
  stdout?: string;
  stderr?: string;
  stdout_truncated?: boolean;
  stderr_truncated?: boolean;
  timed_out?: boolean;
  files?: { name: string; size: number; media_type: string; data_base64: string | null }[];
  /** MCP connector tools: the connector and the tool's own name. */
  connector?: string;
  connector_title?: string;
  tool?: string;
}

export interface StoredMessage {
  id: string;
  object: 'conversation.message';
  parent_id: string | null;
  role: ChatRole;
  content: Part[];
  model: string | null;
  status: MessageState;
  error: string | null;
  finish_reason?: string | null;
  usage: TokenTotals | null;
  created_at: Unix;
}

export interface ConversationDetail {
  conversation: Conversation;
  messages: StoredMessage[];
}

export interface Artifact {
  id: string;
  object: 'artifact';
  conversation_id: string;
  message_id: string;
  key: string;
  version: number;
  kind: ArtifactKind;
  title: string;
  language: string | null;
  content: string;
  created_at: Unix;
}

export interface ConversationEvent {
  type: 'message' | 'delta' | 'reasoning' | 'tool' | 'artifact' | 'done' | 'error';
  message_id: string;
  message?: StoredMessage;
  delta?: string;
  tool?: Part;
  artifact?: Artifact;
  error?: string;
}

export interface Project {
  id: string;
  object: 'project';
  name: string;
  instructions: string;
  org_id: string | null;
  file_ids: string[];
  created_at: Unix;
  updated_at: Unix;
}

export interface Share {
  id: string;
  object: 'share';
  conversation_id: string;
  visibility: ShareVisibility;
  org_id: string | null;
  upto_message_id: string;
  show_name: boolean;
  created_at: Unix;
  revoked_at: Unix | null;
}

export interface CreatedShare {
  token: string;
  path: string;
  share: Share;
}

export interface SharedConversation {
  object: 'shared_conversation';
  /** The link's id, for reporting it. */
  share_id?: string;
  title: string;
  shared_by: string;
  model: string | null;
  visibility: ShareVisibility;
  messages: StoredMessage[];
  shared_at: Unix;
}

export type ReportTarget = 'conversation' | 'message' | 'share_link' | 'user';
export type ReportReason = 'spam' | 'harassment' | 'illegal' | 'sexual' | 'other';

/** `POST /v1/reports`. */
export interface CreateReport {
  target_kind: ReportTarget;
  target_id: string;
  reason: ReportReason;
  details?: string;
}

/** A filed report, as its reporter sees it. */
export interface Report {
  id: string;
  object: 'report';
  target_kind: ReportTarget;
  target_id: string;
  reason: ReportReason;
  details: string;
  status: 'open' | 'resolved' | 'dismissed';
  created_at: Unix;
}

export interface MemoryItem {
  id: string;
  object: 'memory';
  content: string;
  source: 'user' | 'assistant';
  created_at: Unix;
}

export interface ChatSettings {
  object: 'chat_settings';
  memory_enabled: boolean;
  custom_instructions: string;
  default_model: string | null;
  available_tools: string[];
  /** The MCP connectors among `available_tools` (`mcp:<name>`). */
  connectors?: { name: string; title: string; tools: number }[];
  retention_seconds: number;
  /** Deprecated: the account's choice, read with `/v1/me/preferences` instead. */
  theme: 'light' | 'dark' | 'system';
}

export interface FileObject {
  id: string;
  object: 'file';
  bytes: number;
  filename: string;
  purpose: string;
  created_at: Unix;
}
