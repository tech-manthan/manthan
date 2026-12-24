// Test helpers: a scripted fetch, fixtures, and renderApp() which mounts the whole app (query
// client, theme, router with memory history under the base path `/ui`) at a path.
import { act, render, screen, waitFor } from '@testing-library/react';
import { createMemoryHistory } from '@tanstack/react-router';
import { expect, vi } from 'vitest';
import { App } from '../app/App';
import { forgetFragments } from '../app/fragment';
import { api } from '../lib/api/client';
import type { AuthConfig, User } from '../lib/api/types';
import { setBaseForTests } from '../lib/base';
import type { TurnstileApi } from '../lib/captcha';
import { makeQueryClient } from '../lib/query';
import { session } from '../lib/session';

export interface Call {
  method: string;
  path: string;
  query: URLSearchParams;
  body: unknown;
}

export type Handler = (call: Call) => [number, unknown] | undefined;

/** Stubs global fetch. Each call goes to `handler`; unhandled calls answer 404. */
export function fakeApi(handler: Handler): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const u = new URL(url, 'https://manthan.test');
      const call: Call = {
        method: init.method ?? 'GET',
        path: u.pathname,
        query: u.searchParams,
        body: typeof init.body === 'string' ? JSON.parse(init.body) : undefined,
      };
      calls.push(call);
      const out = handler(call) ?? [404, { error: { message: 'Not found.', type: 'not_found_error', code: 'not_found', param: null } }];
      return new Response(out[0] === 204 ? null : JSON.stringify(out[1]), {
        status: out[0],
        headers: { 'content-type': 'application/json' },
      });
    }),
  );
  return calls;
}

export function apiError(status: number, code: string, message: string, param: string | null = null): [number, unknown] {
  return [status, { error: { message, type: 'error', code, param } }];
}

export const plan = {
  id: 'pln_1', name: 'member', display_name: 'Member', rpm: 30, tokens_per_day: 1000, concurrent_streams: 2,
  max_context: 4096, max_output_tokens: 1024, allowed_models: ['*'], priority_max: 'interactive' as const,
};

export function makeUser(role: 'admin' | 'member', over: Partial<User> = {}): User {
  return {
    id: 'usr_self', object: 'user', email: 'me@x.test', display_name: 'Me', role, status: 'active',
    email_verified: true, plan, usage_today: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
    created_at: 1, last_login_at: null, prompt_logging: false, ...over,
  };
}

export function list<T>(data: T[], has_more = false, last_id: string | null = null): [number, unknown] {
  return [200, { object: 'list', data, has_more, last_id }];
}

export function tokens(user: User): [number, unknown] {
  return [200, { token_type: 'Bearer', access_token: 'acc', expires_in: 900, csrf_token: 'csrf', user }];
}

export const SCRIPT = 'https://captcha.example/turnstile/v0/api.js?render=explicit';

export function cfg(over: Partial<AuthConfig> = {}): AuthConfig {
  return {
    signup_mode: 'open', invites_enabled: true, waitlist_enabled: false, password_login: true,
    email_verification_required: false, password_min_length: 8, password_max_length: 128,
    captcha: { provider: 'off', site_key: null, script_url: null }, device_flow: true, ...over,
  };
}

/** A fake Turnstile: render() immediately reports a token. */
export function fakeTurnstile(): { api: TurnstileApi; renders: string[] } {
  const renders: string[] = [];
  const t: TurnstileApi = {
    render: (_el, opts) => {
      renders.push(opts.sitekey);
      opts.callback(`tok-${renders.length}`);
      return `w${renders.length}`;
    },
    reset: () => {},
    remove: () => {},
  };
  return { api: t, renders };
}

/** Clears module state between tests. */
export function resetApp(): void {
  api.clear();
  session.set({ user: null, ready: false, signOutFailed: false });
  forgetFragments();
  setBaseForTests('/ui');
  window.history.replaceState(null, '', '/');
}

/**
 * Mounts the app at `path` (relative to the base, e.g. `/keys`). The session is restored with
 * `user` (or none) before the router starts, as at boot. Answers `/auth/config`, `/healthz` and
 * `/auth/refresh` unless `handler` does.
 */
export async function renderApp(path: string, opts: { user?: User | null; handler?: Handler; config?: AuthConfig } = {}) {
  resetApp();
  const user = opts.user ?? null;
  const calls = fakeApi((c) => {
    const own = opts.handler?.(c);
    if (own) return own;
    if (c.path === '/auth/config') return [200, opts.config ?? cfg()];
    if (c.path === '/healthz') return [200, { status: 'ok' }];
    if (c.path === '/auth/refresh') return user ? tokens(user) : apiError(401, 'invalid_refresh_token', 'No session.');
    if (c.path === '/auth/logout') return [204, null];
    return undefined;
  });
  if (user) {
    const t = tokens(user)[1] as Parameters<typeof api.acceptTokens>[0];
    api.acceptTokens(t);
  }
  session.set({ ready: true });
  const history = createMemoryHistory({ initialEntries: [`/ui${path}`] });
  const qc = makeQueryClient();
  const view = render(<App history={history} queryClient={qc} restore={false} />);
  await waitFor(() => expect(document.querySelector('[data-boot]')).toBeNull());
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
  return { ...view, calls, history, qc };
}

/** Where the router is, without the base path. */
export function currentPath(history: { location: { pathname: string } }): string {
  return history.location.pathname.replace(/^\/ui/, '') || '/';
}

export { screen, waitFor };
