// Test helpers for the chat: a scripted fetch that records each call, fixtures, and renderChat()
// which mounts the whole chat (query client, theme, router on a memory history under `/chat`)
// signed in as a user, at a path.
import { act, render, waitFor } from '@testing-library/react';
import { QueryClientProvider } from '@tanstack/react-query';
import { RouterProvider, createMemoryHistory } from '@tanstack/react-router';
import { expect, vi } from 'vitest';
import { api } from '../lib/api/client';
import { setBaseForTests } from '../lib/base';
import { resetRunsForTests } from '../chat/live';
import { makeQueryClient } from '../lib/query';
import { session } from '../lib/session';
import { AppTheme } from '../app/AppTheme';
import { makeRouter } from '../app/router';
import type { Conversation, StoredMessage, User } from '../lib/api/types';

export interface Call {
  method: string;
  path: string;
  query: URLSearchParams;
  headers: Record<string, string>;
  body: unknown;
}

/** What a handler answers: `[status, json]`, or a whole Response (streams). */
export type Answer = [number, unknown] | Response;
export type Handler = (call: Call) => Answer | undefined;

export function json(status: number, body: unknown): Response {
  return new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
}

export function apiError(status: number, code: string, message: string): [number, unknown] {
  return [status, { error: { message, type: 'error', code, param: null } }];
}

export function list<T>(data: T[]): [number, unknown] {
  return [200, { object: 'list', data, has_more: false, last_id: null }];
}

/** Stubs fetch. Unhandled calls answer 404. Form bodies are kept as FormData. */
export function fakeApi(handler: Handler): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const u = new URL(url, 'https://manthan.test');
      const headers = Object.fromEntries(Object.entries((init.headers ?? {}) as Record<string, string>).map(([k, v]) => [k.toLowerCase(), v]));
      const body = typeof init.body === 'string' ? JSON.parse(init.body) : init.body;
      const call: Call = { method: init.method ?? 'GET', path: u.pathname, query: u.searchParams, headers, body };
      calls.push(call);
      const out = handler(call) ?? apiError(404, 'not_found', 'Not found.');
      return out instanceof Response ? out : json(out[0], out[1]);
    }),
  );
  return calls;
}

export function makeUser(over: Partial<User> = {}): User {
  return {
    id: 'usr_1', object: 'user', email: 'ann@x.test', display_name: 'Ann Lee', role: 'member',
    plan: { id: 'pln_1', name: 'member', display_name: 'Member', tokens_per_day: 10_000, max_context: 8192, allowed_models: ['*'] },
    usage_today: { prompt_tokens: 1000, completion_tokens: 1500, total_tokens: 2500 }, prompt_logging: false, ...over,
  };
}

export function chat(id: string, over: Partial<Conversation> = {}): Conversation {
  const now = Math.floor(Date.now() / 1000);
  return {
    id, object: 'conversation', title: `Chat ${id}`, model: 'main-chat', project_id: null, org_id: null, pinned: false, archived: false,
    current_leaf_id: null, created_at: now, updated_at: now, ...over,
  };
}

export function message(id: string, role: 'user' | 'assistant', text: string, parent: string | null, over: Partial<StoredMessage> = {}): StoredMessage {
  return {
    id, object: 'conversation.message', parent_id: parent, role, content: [{ type: 'text', text }], model: role === 'assistant' ? 'main-chat' : null,
    status: 'complete', error: null, usage: null, created_at: 1, ...over,
  } as StoredMessage;
}

/** A server-sent event stream that the test feeds and ends by hand. */
export function sse(): { response: Response; send: (event: unknown) => void; end: () => void } {
  const enc = new TextEncoder();
  let ctl!: ReadableStreamDefaultController<Uint8Array>;
  const stream = new ReadableStream<Uint8Array>({ start: (c) => (ctl = c) });
  return {
    response: new Response(stream, { status: 200, headers: { 'content-type': 'text/event-stream' } }),
    send: (event) => ctl.enqueue(enc.encode(`event: conversation\ndata: ${JSON.stringify(event)}\n\n`)),
    end: () => ctl.close(),
  };
}

export interface ChatServer {
  user?: User;
  flags?: Record<string, unknown>;
  chats?: Conversation[];
  settings?: Record<string, unknown>;
  models?: { id: string; manthan?: Record<string, unknown> }[];
  handler?: Handler;
}

/** The routes every page asks for, answered from `s`; `s.handler` goes first. */
export function chatServer(s: ChatServer = {}): Handler {
  const user = s.user ?? makeUser();
  return (c) => {
    const own = s.handler?.(c);
    if (own) return own;
    if (c.path === '/auth/config') return [200, { signup_mode: 'open' }];
    if (c.path === '/v1/me/preferences') return [200, { object: 'preferences', theme: null }];
    if (c.path === '/v1/me') return [200, user];
    if (c.path === '/v1/flags') return [200, { object: 'flags', etag: '1', flags: s.flags ?? {} }];
    if (c.path === '/v1/models') return list(s.models ?? [{ id: 'main-chat', manthan: { capabilities: ['chat'], max_context: 8192 } }]);
    if (c.path === '/v1/conversations' && c.method === 'GET') return list(s.chats ?? []);
    if (c.path === '/v1/projects') return list([]);
    if (c.path === '/v1/me/chat-settings' && c.method === 'GET') {
      return [200, { object: 'chat_settings', memory_enabled: false, custom_instructions: '', default_model: null, available_tools: [], retention_seconds: 0, theme: 'system', ...s.settings }];
    }
    return undefined;
  };
}

/** Clears module state between tests. */
export function resetChat(): void {
  api.clear();
  api.org = null;
  session.set({ user: null, ready: false, signOutFailed: false });
  setBaseForTests('/chat');
  resetRunsForTests();
}

/** Mounts the chat at `path` (under the base, e.g. `/settings`), signed in unless `user` is null. */
export async function renderChat(path: string, server: ChatServer & { signedIn?: boolean } = {}) {
  resetChat();
  vi.stubGlobal('matchMedia', (q: string) => ({ matches: false, media: q, addEventListener: () => {}, removeEventListener: () => {} }));
  const calls = fakeApi(chatServer(server));
  const user = server.user ?? makeUser();
  if (server.signedIn !== false) {
    act(() => api.acceptTokens({ token_type: 'Bearer', access_token: 'acc', expires_in: 900, csrf_token: 'csrf', user }));
  }
  session.set({ ready: true });
  const history = createMemoryHistory({ initialEntries: [`/chat${path}`] });
  const router = makeRouter(history);
  const qc = makeQueryClient();
  const view = render(
    <QueryClientProvider client={qc}>
      <AppTheme>
        <RouterProvider router={router} />
      </AppTheme>
    </QueryClientProvider>,
  );
  await act(async () => {
    await router.load();
  });
  await waitFor(() => expect(document.body.textContent).not.toBe(''));
  return { ...view, calls, history, router, qc };
}
