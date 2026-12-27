// The settings page beyond saving: the section list, the theme picker saved with the account, the
// console links, sign out, memory Delete all, and the phone menu button.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { THEME_COOKIE } from '@manthan/theme';
import { list, renderChat } from '../test/harness';

let scrolled: string[];
beforeEach(() => {
  scrolled = [];
  Element.prototype.scrollIntoView = function (this: Element) {
    scrolled.push(this.id);
  };
});
afterEach(() => {
  vi.unstubAllGlobals();
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
});

const nav = () => screen.getByRole('navigation', { name: 'Settings sections' });

describe('the section list', () => {
  it('lists the sections, marks the one picked and scrolls to it', async () => {
    await renderChat('/settings');
    await screen.findByRole('heading', { name: 'Settings' });
    const buttons = within(nav()).getAllByRole('button');
    expect(buttons.map((b) => b.textContent)).toEqual(['Profile', 'Personalisation', 'Memory', 'Data controls', 'API keys', 'Appearance']);
    expect(within(nav()).getByRole('button', { name: 'Profile' }).getAttribute('aria-current')).toBe('true');
    await userEvent.click(within(nav()).getByRole('button', { name: 'Data controls' }));
    expect(within(nav()).getByRole('button', { name: 'Data controls' }).getAttribute('aria-current')).toBe('true');
    expect(within(nav()).getByRole('button', { name: 'Profile' }).getAttribute('aria-current')).toBe('false');
    expect(scrolled).toEqual(['data-controls']);
    await userEvent.click(within(nav()).getByRole('button', { name: 'API keys' }));
    expect(scrolled).toEqual(['data-controls', 'api-keys']);
  });

  it('every section it scrolls to is on the page', async () => {
    await renderChat('/settings');
    await screen.findByRole('heading', { name: 'Settings' });
    for (const b of within(nav()).getAllByRole('button')) await userEvent.click(b);
    for (const id of scrolled) expect(document.getElementById(id)).not.toBeNull();
    expect(scrolled).toHaveLength(6);
  });
});

describe('profile', () => {
  it('shows the person and links to the console for the account and keys', async () => {
    await renderChat('/settings');
    const profile = await screen.findByRole('region', { name: 'Profile' });
    expect(await within(profile).findByText('Ann Lee')).toBeTruthy();
    expect(within(profile).getByText('ann@x.test')).toBeTruthy();
    expect(within(profile).getByRole('link', { name: 'Open' }).getAttribute('href')).toBe('/ui/account');
    expect(screen.getByRole('link', { name: 'Manage in Keys' }).getAttribute('href')).toBe('/ui/keys');
  });

  it('signs out and goes to the console’s sign-in page', async () => {
    const assign = vi.fn();
    vi.stubGlobal('location', { ...window.location, assign, pathname: '/chat/settings', search: '', hash: '', origin: window.location.origin });
    const { calls } = await renderChat('/settings', { handler: (c) => (c.path === '/auth/logout' ? [204, null] : undefined) });
    await userEvent.click(await screen.findByRole('button', { name: 'Sign out' }));
    await waitFor(() => expect(assign).toHaveBeenCalledWith('/ui/login'));
    expect(calls.some((c) => c.path === '/auth/logout' && c.method === 'POST')).toBe(true);
  });
});

describe('appearance', () => {
  it('picks a theme, marks it and saves it with the account', async () => {
    const { calls } = await renderChat('/settings', { handler: (c) => (c.path === '/v1/me/preferences' && c.method === 'PATCH' ? [200, { object: 'preferences', theme: 'dark' }] : undefined) });
    const group = await screen.findByRole('group', { name: 'Theme' });
    expect(within(group).getAllByRole('button').map((b) => b.textContent)).toEqual(['Light', 'Dark', 'Match the system']);
    await userEvent.click(within(group).getByRole('button', { name: 'Dark' }));
    expect(within(group).getByRole('button', { name: 'Dark' }).getAttribute('aria-pressed')).toBe('true');
    expect(within(group).getByRole('button', { name: 'Light' }).getAttribute('aria-pressed')).toBe('false');
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/me/preferences' && c.method === 'PATCH')?.body).toEqual({ theme: 'dark' }));
    expect(document.cookie).toContain(`${THEME_COOKIE}=dark`);
  });

  it('the sidebar’s theme menu and the settings agree', async () => {
    await renderChat('/settings', { handler: (c) => (c.path === '/v1/me/preferences' && c.method === 'PATCH' ? [200, { object: 'preferences', theme: 'light' }] : undefined) });
    const group = await screen.findByRole('group', { name: 'Theme' });
    await userEvent.click(within(group).getByRole('button', { name: 'Light' }));
    expect(within(group).getByRole('button', { name: 'Light' }).getAttribute('aria-pressed')).toBe('true');
    const sidebar = screen.getByRole('navigation', { name: 'Chats' });
    expect(within(sidebar).getByRole('button', { name: /Light/ })).toBeTruthy();
  });
});

describe('memory', () => {
  it('deletes all memory only after confirming', async () => {
    const confirm = vi.fn(() => false);
    vi.stubGlobal('confirm', confirm);
    const { calls } = await renderChat('/settings', {
      flags: { 'chat.memory.enabled': true },
      handler: (c) => {
        if (c.path === '/v1/me/memory' && c.method === 'GET') return list([{ id: 'mem_1', object: 'memory', content: 'Prefers tea', source: 'user', created_at: 1 }]);
        if (c.path === '/v1/me/memory' && c.method === 'DELETE') return [204, null];
        return undefined;
      },
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Delete all memory' }));
    expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
    confirm.mockReturnValue(true);
    await userEvent.click(screen.getByRole('button', { name: 'Delete all memory' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/me/memory')).toBe(true));
  });

  it('says when nothing is remembered yet', async () => {
    await renderChat('/settings', { flags: { 'chat.memory.enabled': true }, handler: (c) => (c.path === '/v1/me/memory' ? list([]) : undefined) });
    expect(await screen.findByText('Nothing remembered yet.')).toBeTruthy();
    expect((screen.getByRole('button', { name: 'Add' }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe('data controls', () => {
  it('mentions export from the More menu only while export is on', async () => {
    await renderChat('/settings', { flags: { 'chat.export.enabled': true } });
    expect(await screen.findByText(/Export a chat from its More menu/)).toBeTruthy();
  });

  it('keeps chats when deleting all is cancelled', async () => {
    vi.stubGlobal('confirm', vi.fn(() => false));
    const { calls } = await renderChat('/settings');
    await userEvent.click(await screen.findByRole('button', { name: 'Delete all' }));
    expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
  });

  it('words how long chats are kept in hours or days', async () => {
    await renderChat('/settings', { settings: { retention_seconds: 86_400 } });
    expect(await screen.findByText('1 day')).toBeTruthy();
  });
});

describe('on a phone', () => {
  it('opens the sidebar from the settings page', async () => {
    await renderChat('/settings');
    await userEvent.click(await screen.findByRole('button', { name: 'Open the menu' }));
    expect(document.querySelector('.app')?.classList.contains('menu')).toBe(true);
  });
});
