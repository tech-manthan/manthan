import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { currentPath, list, makeUser, renderApp, screen, waitFor } from '../test/harness';

afterEach(() => vi.unstubAllGlobals());

const quiet = (c: { path: string }) => (c.path === '/v1/me/api-keys' || c.path === '/admin/invites' || c.path === '/admin/audit' || c.path === '/admin/usage' || c.path === '/admin/models' ? list([]) : undefined);

describe('app shell', () => {
  it('shows every admin section and marks the current one', async () => {
    await renderApp('/keys', { user: makeUser('admin'), handler: quiet });
    const nav = await screen.findByRole('navigation', { name: 'Main' });
    const names = [...nav.querySelectorAll('a')].map((a) => a.textContent);
    expect(names).toEqual(['Overview', 'Models', 'Usage', 'People', 'Keys', 'Settings']);
    expect(screen.getByRole('link', { name: 'Keys', current: 'page' })).toBeTruthy();
  });

  it('shows members only their keys', async () => {
    await renderApp('/keys', { user: makeUser('member'), handler: quiet });
    const nav = await screen.findByRole('navigation', { name: 'Main' });
    expect([...nav.querySelectorAll('a')].map((a) => a.textContent)).toEqual(['Keys']);
  });

  it('has a skip link to the main content', async () => {
    await renderApp('/keys', { user: makeUser('member'), handler: quiet });
    const skip = await screen.findByRole('link', { name: 'Skip to content' });
    expect(skip.getAttribute('href')).toBe('#main');
    expect(document.getElementById('main')).not.toBeNull();
  });

  it('signs out from the account menu', async () => {
    const { calls, history } = await renderApp('/keys', { user: makeUser('member'), handler: quiet });
    await userEvent.click(await screen.findByRole('button', { name: /Account menu/ }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Sign out' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/auth/logout')).toBe(true));
    await waitFor(() => expect(currentPath(history)).toBe('/login'));
  });

  it('sends signed-out visitors to sign in, keeping where they were going', async () => {
    const { history } = await renderApp('/keys');
    await waitFor(() => expect(currentPath(history)).toBe('/login'));
    expect(history.location.search).toContain('next=%2Fui%2Fkeys');
  });

  it('tells members admin pages are for admins', async () => {
    await renderApp('/admin', { user: makeUser('member') });
    expect(await screen.findByRole('heading', { name: /admins/i })).toBeTruthy();
  });

  it('loads each admin section on first visit, with its tabs', async () => {
    await renderApp('/admin/models', { user: makeUser('admin'), handler: quiet });
    expect(await screen.findByRole('heading', { level: 1, name: 'Models' })).toBeTruthy();
    expect(screen.getByRole('link', { name: 'On this server', current: 'page' })).toBeTruthy();
  });

  it('moves old admin paths to their new place', async () => {
    const { history } = await renderApp('/admin/users', { user: makeUser('admin') });
    await waitFor(() => expect(currentPath(history)).toBe('/admin/people'));
  });

  it('shows a not-found page for unknown paths', async () => {
    await renderApp('/no-such-page', { user: makeUser('member') });
    expect(await screen.findByText('404')).toBeTruthy();
  });
});

describe('docs links', () => {
  it('links the header and the page head to /docs', async () => {
    await renderApp('/admin/models', { user: makeUser('admin'), handler: quiet });
    expect((await screen.findByRole('link', { name: 'Docs' })).getAttribute('href')).toBe('/docs/');
    expect((await screen.findByRole('link', { name: 'Learn more' })).getAttribute('href')).toBe('/docs/admin/models/');
  });

  it('hides them when the server turns the docs off', async () => {
    const off = (c: { path: string }) => (c.path === '/v1/flags' ? ([200, { object: 'flags', etag: '"x"', flags: { 'features.docs': false } }] as [number, unknown]) : quiet(c));
    const { calls } = await renderApp('/admin/models', { user: makeUser('admin'), handler: off });
    await screen.findByRole('heading', { level: 1, name: 'Models' });
    await waitFor(() => expect(calls.some((c) => c.path === '/v1/flags')).toBe(true));
    await waitFor(() => expect(screen.queryByRole('link', { name: 'Docs' })).toBeNull());
    expect(screen.queryByRole('link', { name: 'Learn more' })).toBeNull();
  });
});
