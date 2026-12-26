// The API calls of the chat. Every path is a same-origin absolute path; ids are encoded.
import { api, type ApiClient } from './client';
import type {
  Artifact, AuthConfig, ChatSettings, ClientFlags, Conversation, ConversationDetail, CreatedShare, FileObject,
  ListPage, MemoryItem, Model, Org, Project, Share, ShareVisibility, SharedConversation, User,
  CreateReport, Report,
} from './types';

import type { Mode } from '@manthan/theme';

/** `GET /v1/me/preferences`. */
export interface Preferences {
  object: 'preferences';
  /** Null until the person chooses. */
  theme: Mode | null;
}

const enc = encodeURIComponent;

export interface ListChats {
  q?: string;
  project_id?: string;
  archived?: boolean;
  pinned?: boolean;
  after?: string;
  limit?: number;
}

export function endpoints(c: ApiClient) {
  const get = <T,>(path: string, query?: Record<string, string | number | boolean | undefined>) => c.request<T>('GET', path, { query });
  return {
    authConfig: () => c.request<AuthConfig>('GET', '/auth/config', { auth: false }),
    me: () => get<User>('/v1/me'),
    flags: () => get<ClientFlags>('/v1/flags'),
    models: () => get<ListPage<Model>>('/v1/models'),
    orgs: () => c.request<ListPage<Org>>('GET', '/v1/orgs', { auth: true }),

    chats: (q: ListChats = {}) => get<ListPage<Conversation>>('/v1/conversations', { ...q, limit: q.limit ?? 50 }),
    chat: (id: string) => get<ConversationDetail>(`/v1/conversations/${enc(id)}`),
    createChat: (body: { title?: string; model?: string; project_id?: string }) =>
      c.request<Conversation>('POST', '/v1/conversations', { body }),
    updateChat: (id: string, body: Partial<{ title: string; model: string; pinned: boolean; archived: boolean; project_id: string; current_leaf_id: string }>) =>
      c.request<Conversation>('PATCH', `/v1/conversations/${enc(id)}`, { body }),
    deleteChat: (id: string) => c.request<unknown>('DELETE', `/v1/conversations/${enc(id)}`),
    deleteAllChats: () => c.request<{ deleted: number }>('DELETE', '/v1/conversations'),
    stop: (id: string) => c.request<{ stopped: boolean }>('POST', `/v1/conversations/${enc(id)}/stop`, { body: {} }),
    approveTool: (id: string, callId: string, decision: 'allow' | 'deny') =>
      c.request<{ object: string; accepted: boolean }>('POST', `/v1/conversations/${enc(id)}/tool-calls/${enc(callId)}/approval`, { body: { decision } }),
    artifacts: (id: string) => get<ListPage<Artifact>>(`/v1/conversations/${enc(id)}/artifacts`),
    shares: (id: string) => get<ListPage<Share>>(`/v1/conversations/${enc(id)}/shares`),
    share: (id: string, body: { visibility: ShareVisibility; show_name: boolean; upto_message_id?: string }) =>
      c.request<CreatedShare>('POST', `/v1/conversations/${enc(id)}/shares`, { body }),
    revokeShare: (id: string) => c.request<unknown>('DELETE', `/v1/shares/${enc(id)}`),
    report: (body: CreateReport) => c.request<Report>('POST', '/v1/reports', { body }),
    shared: (token: string) => c.request<SharedConversation>('GET', `/public/shares/${enc(token)}`),
    exportUrl: (id: string, format: 'markdown' | 'json') => `/v1/conversations/${enc(id)}/export?format=${format}`,

    projects: () => get<ListPage<Project>>('/v1/projects'),
    project: (id: string) => get<Project>(`/v1/projects/${enc(id)}`),
    createProject: (body: { name: string; instructions?: string }) => c.request<Project>('POST', '/v1/projects', { body }),
    updateProject: (id: string, body: Partial<{ name: string; instructions: string }>) =>
      c.request<Project>('PATCH', `/v1/projects/${enc(id)}`, { body }),
    deleteProject: (id: string) => c.request<unknown>('DELETE', `/v1/projects/${enc(id)}`),
    addProjectFile: (id: string, file_id: string) => c.request<Project>('POST', `/v1/projects/${enc(id)}/files`, { body: { file_id } }),
    removeProjectFile: (id: string, file: string) => c.request<Project>('DELETE', `/v1/projects/${enc(id)}/files/${enc(file)}`),

    file: (id: string) => get<FileObject>(`/v1/files/${enc(id)}`),
    memory: () => get<ListPage<MemoryItem>>('/v1/me/memory'),
    remember: (content: string) => c.request<MemoryItem>('POST', '/v1/me/memory', { body: { content } }),
    forget: (id: string) => c.request<unknown>('DELETE', `/v1/me/memory/${enc(id)}`),
    forgetAll: () => c.request<unknown>('DELETE', '/v1/me/memory'),
    settings: () => get<ChatSettings>('/v1/me/chat-settings'),
    /** The person's own choices, kept with the account: the light, dark or system theme. */
    preferences: () => get<Preferences>('/v1/me/preferences'),
    updatePreferences: (body: Partial<Pick<Preferences, 'theme'>>) => c.request<Preferences>('PATCH', '/v1/me/preferences', { body }),
    updateSettings: (body: Partial<{ memory_enabled: boolean; custom_instructions: string; default_model: string }>) =>
      c.request<ChatSettings>('PATCH', '/v1/me/chat-settings', { body }),
  };
}

export const ep = endpoints(api);

/** Uploads one file through the Files API, reporting progress is not possible with fetch; resolves the file. */
export async function upload(file: File, signal?: AbortSignal): Promise<FileObject> {
  const form = new FormData();
  form.set('purpose', 'user_data');
  form.set('file', file);
  const res = await api.raw('POST', '/v1/files', { form, signal });
  return (await res.json()) as FileObject;
}

/** Downloads an export with the session's token, then saves it. */
export async function download(path: string, name: string): Promise<void> {
  const res = await api.raw('GET', path, { headers: { accept: '*/*' } });
  const blob = await res.blob();
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Server-side speech to text (`chat.voice.mode` = `server`). */
export async function transcribe(audio: Blob, model: string): Promise<string> {
  const form = new FormData();
  form.set('model', model);
  form.set('file', audio, 'speech.webm');
  const res = await api.raw('POST', '/v1/audio/transcriptions', { form });
  const body = (await res.json()) as { text?: string };
  return body.text ?? '';
}
