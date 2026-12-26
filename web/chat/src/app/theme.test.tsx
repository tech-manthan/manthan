// The chat on the shared theme: the picker, the server's theme and the account's saved choice.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { readChoice, THEME_COOKIE, ThemeMenu } from '@manthan/theme';
import { api } from '../lib/api/client';
import type { User } from '../lib/api/types';
import { makeQueryClient } from '../lib/query';
import { AppTheme } from './AppTheme';

interface Call {
  method: string;
  path: string;
  body: unknown;
}

const USER = { id: 'usr_1', object: 'user', email: 'a@example.test', display_name: 'Ann', role: 'member' } as User;

function fakeApi(saved: string | null): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
    const call = { method: init.method ?? 'GET', path: input.split('?')[0]!, body: init.body ? JSON.parse(String(init.body)) : undefined };
    calls.push(call);
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
    if (call.path === '/auth/config') return json(200, { theme: { mode: 'light', accent: '#2E7DFF' } });
    if (call.path === '/v1/me/preferences') {
      const theme = call.method === 'PATCH' ? (call.body as { theme: string }).theme : saved;
      return json(200, { object: 'preferences', theme });
    }
    return json(404, { error: { message: 'Not found.' } });
  });
  return calls;
}

function show() {
  render(
    <QueryClientProvider client={makeQueryClient()}>
      <AppTheme>
        <ThemeMenu />
      </AppTheme>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }));
});

afterEach(() => {
  act(() => api.clear());
  vi.unstubAllGlobals();
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
  delete document.documentElement.dataset.theme;
});

describe('the chat theme', () => {
  it("follows the server's theme, and the picker saves the choice with the account", async () => {
    const calls = fakeApi(null);
    act(() => api.acceptTokens({ token_type: 'Bearer', access_token: 't', expires_in: 60, user: USER }));
    show();
    await waitFor(() => expect(document.documentElement.style.getPropertyValue('--accent')).toBe('#2E7DFF'));
    expect(document.documentElement.dataset.theme).toBe('light');
    await userEvent.click(screen.getByRole('button', { name: 'Theme: Light' }));
    await userEvent.click(screen.getByRole('menuitemradio', { name: 'Dark' }));
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'));
    expect(readChoice()).toBe('dark');
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')).toEqual({ method: 'PATCH', path: '/v1/me/preferences', body: { theme: 'dark' } }));
    expect(calls.some((c) => c.path === '/v1/me/chat-settings')).toBe(false);
  });

  it("takes the account's saved choice after sign-in", async () => {
    fakeApi('dark');
    document.cookie = `${THEME_COOKIE}=light; Path=/`;
    show();
    expect(screen.getByRole('button', { name: 'Theme: Light' })).toBeTruthy();
    act(() => api.acceptTokens({ token_type: 'Bearer', access_token: 't', expires_in: 60, user: USER }));
    await screen.findByRole('button', { name: 'Theme: Dark' });
    expect(readChoice()).toBe('dark');
  });

  it('signed out, uses the cookie alone', async () => {
    const calls = fakeApi('dark');
    show();
    await userEvent.click(await screen.findByRole('button', { name: /^Theme:/ }));
    await userEvent.click(screen.getByRole('menuitemradio', { name: 'System' }));
    expect(readChoice()).toBe('system');
    expect(calls.some((c) => c.path.startsWith('/v1/me/'))).toBe(false);
  });
});
