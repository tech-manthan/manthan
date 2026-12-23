import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync } from 'svelte';
import { setBaseForTests } from './lib/base';
import { loc } from './lib/router.svelte';
import { session } from './lib/session.svelte';
import { fakeApi, list, makeUser, render, settle } from './test/harness';
import App from './App.svelte';

let view: ReturnType<typeof render> | null = null;
beforeEach(() => {
  setBaseForTests('/ui');
  session.ready = true;
  fakeApi((c) => (c.path === '/v1/me' ? [200, makeUser('member')] : list([])));
});
afterEach(() => {
  view?.destroy();
  view = null;
  session.user = null;
  vi.unstubAllGlobals();
});

function at(path: string): void {
  window.history.replaceState(null, '', `/ui${path}`);
  loc.sync();
}

describe('App shell', () => {
  it('gives admins the sidebar with aria-current, and a skip link to main', async () => {
    session.user = makeUser('admin');
    at('/admin/flags');
    view = render(App);
    await settle();
    const nav = view.target.querySelector('nav[aria-label="Main"]');
    const labels = [...(nav?.querySelectorAll('a') ?? [])].map((a) => a.textContent?.trim());
    expect(labels).toEqual(['Manthan', 'Dashboard', 'Models', 'Model catalog', 'Users', 'Invites', 'Waitlist', 'Plans', 'Flags', 'Usage', 'Audit log', 'Account']);
    expect(nav?.querySelector('a[aria-current="page"]')?.textContent?.trim()).toBe('Flags');
    expect(view.target.querySelector('a.skip')?.getAttribute('href')).toBe('#main');
    expect(view.target.querySelector('main#main')).not.toBeNull();
  });

  it('shows members only Account, and the user menu opens and closes with Escape', async () => {
    session.user = makeUser('member');
    at('/account');
    view = render(App);
    await settle();
    const nav = view.target.querySelector('nav[aria-label="Main"]');
    expect([...(nav?.querySelectorAll('.nav-list a') ?? [])].map((a) => a.textContent?.trim())).toEqual(['Account']);
    const button = view.target.querySelector<HTMLButtonElement>('.user-button');
    button?.click();
    flushSync();
    expect(button?.getAttribute('aria-expanded')).toBe('true');
    expect(view.target.querySelector('#user-menu')?.textContent).toContain('Sign out');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    flushSync();
    expect(button?.getAttribute('aria-expanded')).toBe('false');
    expect(view.target.querySelector('#user-menu')).toBeNull();
  });

  it('puts public pages in the split layout, without the sidebar', async () => {
    at('/login');
    view = render(App);
    await settle();
    expect(view.target.querySelector('.split-about')?.textContent).toContain('A private server for language models.');
    expect(view.target.querySelector('nav[aria-label="Main"]')).toBeNull();
    expect(view.target.querySelector('#login-email')).not.toBeNull();
  });
});
