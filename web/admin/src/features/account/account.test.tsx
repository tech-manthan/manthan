import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { apiError, list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';

afterEach(() => vi.unstubAllGlobals());

function handler(over: (c: Call) => [number, unknown] | undefined = () => undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const o = over(c);
    if (o) return o;
    if (c.path === '/v1/me') return [200, makeUser('member', { email_verified: false })];
    if (c.path === '/v1/me/invites' && c.method === 'GET') return list([]);
    if (c.path === '/auth/verify-email/resend') return [204, null];
    if (c.path === '/auth/password/change') return [204, null];
    return undefined;
  };
}

describe('account page', () => {
  it('shows the profile and resends verification', async () => {
    const { calls } = await renderApp('/account', { user: makeUser('member', { email_verified: false }), handler: handler() });
    expect(await screen.findByText('Not verified')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Resend verification email' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/auth/verify-email/resend')).toBe(true));
  });

  it('checks the two new passwords match before sending', async () => {
    const { calls } = await renderApp('/account', { user: makeUser('member'), handler: handler() });
    await userEvent.type(await screen.findByLabelText('Current password'), 'old');
    await userEvent.type(screen.getByLabelText('New password'), 'correct horse battery');
    await userEvent.type(screen.getByLabelText('Type it again'), 'something else');
    await userEvent.click(screen.getByRole('button', { name: 'Change password' }));
    expect((await screen.findByRole('alert')).textContent).toContain('do not match');
    expect(calls.some((c) => c.path.includes('/password'))).toBe(false);
  });

  it('asks for verification before invites', async () => {
    await renderApp('/account', {
      user: makeUser('member', { email_verified: false }),
      handler: handler((c) => (c.path === '/v1/me/invites' ? apiError(403, 'email_not_verified', 'Verify first.') : undefined)),
    });
    expect(await screen.findByTestId('invites-need-verify')).toBeTruthy();
  });

  const flags = (on: Record<string, boolean>) => [200, { object: 'flags', etag: '"x"', flags: on }] as [number, unknown];

  it('hides the data section while both flags are off', async () => {
    await renderApp('/account', { user: makeUser('member'), handler: handler((c) => (c.path === '/v1/flags' ? flags({}) : undefined)) });
    expect(await screen.findByRole('heading', { name: 'Profile' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Download my data' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Delete my account' })).toBeNull();
  });

  it('downloads the data export when its flag is on', async () => {
    const created = vi.fn(() => 'blob:x');
    vi.stubGlobal('URL', Object.assign(URL, { createObjectURL: created, revokeObjectURL: vi.fn() }));
    const { calls } = await renderApp('/account', {
      user: makeUser('member'),
      handler: handler((c) => {
        if (c.path === '/v1/flags') return flags({ 'features.account_export': true });
        if (c.path === '/v1/me/export') return [200, { object: 'account.export' }];
        return undefined;
      }),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Download my data' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/v1/me/export')).toBe(true));
    expect(await screen.findByText(/downloaded as account-export.json/)).toBeTruthy();
    expect(created).toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: 'Delete my account' })).toBeNull();
  });

  it('deletes the account only after the address is typed, asking for the password when the sign-in is old', async () => {
    const me = makeUser('member');
    let attempts = 0;
    const { calls } = await renderApp('/account', {
      user: me,
      handler: handler((c) => {
        if (c.path === '/v1/flags') return flags({ 'features.account_delete': true });
        if (c.path === '/v1/me') return [200, me];
        if (c.path === '/v1/me/delete') {
          attempts += 1;
          return attempts === 1 ? apiError(403, 'reauthentication_required', 'Sign in again.') : [204, null];
        }
        if (c.path === '/auth/logout') return [204, null];
        return undefined;
      }),
    });
    const button = await screen.findByRole('button', { name: 'Delete my account' });
    expect((button as HTMLButtonElement).disabled).toBe(true);
    await userEvent.type(screen.getByLabelText(/Type your email address/), 'wrong@example.test');
    expect((button as HTMLButtonElement).disabled).toBe(true);
    await userEvent.clear(screen.getByLabelText(/Type your email address/));
    await userEvent.type(screen.getByLabelText(/Type your email address/), me.email.toUpperCase());
    expect((button as HTMLButtonElement).disabled).toBe(false);
    await userEvent.click(button);
    expect(await screen.findByText(/type your password/)).toBeTruthy();
    await userEvent.type(screen.getByLabelText('Your password'), 'hunter2 hunter2');
    await userEvent.click(screen.getByRole('button', { name: 'Delete my account' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/auth/logout')).toBe(true));
    const sent = calls.filter((c) => c.path === '/v1/me/delete').map((c) => c.body);
    expect(sent).toEqual([{ confirm: me.email.toUpperCase() }, { confirm: me.email.toUpperCase(), current_password: 'hunter2 hunter2' }]);
  });

  it('says why when the person is the only owner of an organisation', async () => {
    await renderApp('/account', {
      user: makeUser('member'),
      handler: handler((c) => {
        if (c.path === '/v1/flags') return flags({ 'features.account_delete': true });
        if (c.path === '/v1/me/delete') return apiError(409, 'last_owner', 'You are the only owner of Acme.');
        return undefined;
      }),
    });
    const me = makeUser('member');
    await userEvent.type(await screen.findByLabelText(/Type your email address/), me.email);
    await userEvent.click(screen.getByRole('button', { name: 'Delete my account' }));
    expect((await screen.findByRole('alert')).textContent).toContain('only owner of Acme');
  });
});
