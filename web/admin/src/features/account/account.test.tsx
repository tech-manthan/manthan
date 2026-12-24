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
});
