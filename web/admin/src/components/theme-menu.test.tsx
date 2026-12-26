import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { CHAT_THEME_COOKIE, THEME_COOKIE } from '../lib/theme/choice';
import { cfg, list, makeUser, renderApp, screen, waitFor } from '../test/harness';

/** A fake `prefers-color-scheme: dark` query whose answer the test can change. */
function fakeDevice(dark: boolean) {
  const listeners = new Set<() => void>();
  const mq = {
    matches: dark,
    media: '(prefers-color-scheme: dark)',
    addEventListener: (_: string, l: () => void) => listeners.add(l),
    removeEventListener: (_: string, l: () => void) => listeners.delete(l),
  };
  vi.stubGlobal('matchMedia', () => mq);
  return {
    set(next: boolean) {
      mq.matches = next;
      for (const l of listeners) l();
    },
  };
}

function clearCookies(): void {
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
  document.cookie = `${CHAT_THEME_COOKIE}=; Path=/chat; Max-Age=0`;
}

beforeEach(() => {
  clearCookies();
  delete document.documentElement.dataset.theme;
});

afterEach(() => {
  vi.unstubAllGlobals();
  clearCookies();
  document.querySelector('meta[name="manthan-chat"]')?.remove();
});

const quiet = (c: { path: string }) => (c.path.startsWith('/v1/me/') || c.path.startsWith('/admin/') ? list([]) : undefined);

async function pick(name: 'System' | 'Light' | 'Dark'): Promise<void> {
  await userEvent.click(await screen.findByRole('button', { name: /^Theme:/ }));
  await userEvent.click(await screen.findByRole('menuitemradio', { name }));
}

describe('theme picker', () => {
  it.each([
    ['the front page', '/welcome', null],
    ['the sign-in page', '/login', null],
    ['a centred page', '/forgot-password', null],
    ['the signed-in console', '/keys', makeUser('member')],
  ])('is on %s and choosing Dark applies it and saves it', async (_, path, user) => {
    fakeDevice(false);
    await renderApp(path, { user, handler: quiet });
    const button = await screen.findByRole('button', { name: 'Theme: System' });
    expect(document.documentElement.dataset.theme).toBe('light');
    await pick('Dark');
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'));
    expect(document.cookie).toContain(`${THEME_COOKIE}=dark`);
    expect(button.getAttribute('aria-label')).toBe('Theme: Dark');
  });

  it('marks the current choice and works from the keyboard', async () => {
    fakeDevice(false);
    await renderApp('/login');
    const button = await screen.findByRole('button', { name: 'Theme: System' });
    button.focus();
    await userEvent.keyboard('{Enter}');
    expect((await screen.findByRole('menuitemradio', { name: 'System' })).getAttribute('aria-checked')).toBe('true');
    expect(screen.getByRole('menuitemradio', { name: 'Dark' }).getAttribute('aria-checked')).toBe('false');
    await userEvent.keyboard('{ArrowDown}{ArrowDown}{Enter}');
    await waitFor(() => expect(document.cookie).toContain(`${THEME_COOKIE}=dark`));
    expect(document.documentElement.dataset.theme).toBe('dark');
  });

  it('System follows the device, live', async () => {
    const device = fakeDevice(true);
    document.cookie = `${THEME_COOKIE}=light; Path=/`;
    await renderApp('/login');
    await screen.findByRole('button', { name: 'Theme: Light' });
    expect(document.documentElement.dataset.theme).toBe('light');
    await pick('System');
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'));
    expect(document.cookie).toContain(`${THEME_COOKIE}=system`);
    act(() => device.set(false));
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('light'));
  });

  it("wins over the server's mode, which is the default until the person chooses", async () => {
    fakeDevice(false);
    const config = cfg({ theme: { mode: 'dark', accent: '#2E7DFF' } });
    await renderApp('/login', { config });
    await screen.findByRole('button', { name: 'Theme: Dark' });
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'));
    await pick('Light');
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('light'));
    // The admin's accent still applies.
    expect(document.documentElement.style.getPropertyValue('--accent')).toBe('#2E7DFF');
  });

  it('keeps the web chat the same: its own copy is dropped and the saved setting updated', async () => {
    fakeDevice(false);
    const meta = document.createElement('meta');
    meta.name = 'manthan-chat';
    meta.content = '/chat';
    document.head.append(meta);
    const { calls } = await renderApp('/keys', { user: makeUser('member'), handler: quiet });
    await pick('Dark');
    await waitFor(() => expect(calls.some((c) => c.method === 'PATCH' && c.path === '/v1/me/chat-settings')).toBe(true));
    expect(calls.find((c) => c.method === 'PATCH' && c.path === '/v1/me/chat-settings')?.body).toEqual({ theme: 'dark' });
  });

  it('signed out, it does not touch the chat settings', async () => {
    fakeDevice(false);
    const { calls } = await renderApp('/login');
    await pick('Dark');
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'));
    expect(calls.some((c) => c.path === '/v1/me/chat-settings')).toBe(false);
  });
});
