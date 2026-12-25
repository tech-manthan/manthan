import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { list, makeUser, renderApp, screen, tokens, waitFor, currentPath, type Call } from '../../test/harness';
import { stepFromHash } from './SecondStep';
import { fromB64url, toB64url } from '../../lib/passkey';

afterEach(() => vi.unstubAllGlobals());

const methods = (over: Record<string, unknown> = {}) => ({
  object: 'sign_in_methods',
  password: true,
  passkey: false,
  magic_link: false,
  email_code: false,
  providers: [],
  ...over,
});
const step = { status: 'mfa_required', challenge_id: '01900000-0000-7000-8000-000000000001', methods: ['totp', 'recovery_code'], expires_at: 1, setup_required: false };

describe('sign-in methods', () => {
  it('shows a button only for each method that is on', async () => {
    await renderApp('/login', {
      handler: (c) =>
        c.path === '/auth/providers'
          ? [200, methods({ magic_link: true, providers: [{ slug: 'google', kind: 'oidc', display_name: 'Google', preset: 'google' }, { slug: 'corp', kind: 'ldap', display_name: 'Corp directory' }] })]
          : undefined,
    });
    const google = await screen.findByRole('link', { name: 'Continue with Google' });
    expect(google.getAttribute('href')).toBe('/auth/sso/google/start');
    expect(screen.getByRole('link', { name: 'Email me a sign-in link' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Sign in with a passkey' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Corp directory' }));
    expect(await screen.findByLabelText('User name')).toBeTruthy();
  });

  it('shows no other methods when none is on', async () => {
    await renderApp('/login', { handler: (c) => (c.path === '/auth/providers' ? [200, methods()] : undefined) });
    await screen.findByRole('button', { name: 'Sign in' });
    expect(screen.queryByRole('group', { name: 'Other ways to sign in' })).toBeNull();
  });

  it('asks for the second step after a 202 and then signs in', async () => {
    const me = makeUser('member');
    const { calls, history } = await renderApp('/login', {
      handler: (c: Call) => {
        if (c.path === '/auth/login') return [202, step];
        if (c.path === '/auth/mfa/verify') return tokens(me);
        return undefined;
      },
    });
    await userEvent.type(screen.getByLabelText('Email'), 'me@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'pw');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect(await screen.findByRole('heading', { name: 'Two-step sign-in' })).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Use a recovery code' }));
    await userEvent.type(screen.getByLabelText('Recovery code'), 'abcd-efgh');
    await userEvent.click(screen.getByRole('button', { name: 'Continue' }));
    await waitFor(() => expect(currentPath(history)).toBe('/keys'));
    expect(calls.find((c) => c.path === '/auth/mfa/verify')?.body).toMatchObject({ challenge_id: step.challenge_id, recovery_code: 'abcd-efgh', token_delivery: 'cookie' });
  });

  it('explains a provider error that comes back in the fragment', async () => {
    await renderApp('/login#error=invalid_token');
    expect((await screen.findByRole('alert')).textContent).toContain('took too long');
  });

  it('reads a second step from the fragment', () => {
    expect(stepFromHash('#mfa=abc&methods=totp,passkey,junk&setup=1')).toMatchObject({ challenge_id: 'abc', methods: ['totp', 'passkey'], setup_required: true });
    expect(stepFromHash('#error=x')).toBeNull();
  });

  it('signs in with the code from an email', async () => {
    const me = makeUser('member');
    const { calls, history } = await renderApp('/login/email', {
      handler: (c) => {
        if (c.path === '/auth/providers') return [200, methods({ email_code: true })];
        if (c.path === '/auth/email-login/start') return [202, { status: 'sent', challenge_id: step.challenge_id }];
        if (c.path === '/auth/email-login/finish') return tokens(me);
        return undefined;
      },
    });
    await userEvent.type(await screen.findByLabelText('Email'), 'me@x.test');
    await userEvent.click(screen.getByRole('button', { name: 'Email me a code' }));
    await userEvent.type(await screen.findByLabelText('Code'), '123456');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() => expect(currentPath(history)).not.toBe('/login/email'));
    expect(calls.find((c) => c.path === '/auth/email-login/start')?.body).toMatchObject({ email: 'me@x.test', method: 'code' });
    expect(calls.find((c) => c.path === '/auth/email-login/finish')?.body).toMatchObject({ challenge_id: step.challenge_id, code: '123456' });
  });

  it('signs in from the link in an email', async () => {
    const me = makeUser('member');
    const { calls } = await renderApp('/login/email#token=tok-1', {
      handler: (c) => (c.path === '/auth/email-login/finish' ? tokens(me) : c.path === '/auth/providers' ? [200, methods({ magic_link: true })] : undefined),
    });
    await waitFor(() => expect(calls.find((c) => c.path === '/auth/email-login/finish')?.body).toMatchObject({ token: 'tok-1' }));
  });

  it('round-trips base64url', () => {
    const bytes = new Uint8Array([0, 250, 251, 252, 253, 254, 255]);
    const s = toB64url(bytes);
    expect(s).toBe('APr7_P3-_w');
    expect(new Uint8Array(fromB64url(s ?? ''))).toEqual(bytes);
  });
});

describe('account security', () => {
  const passkey = { id: '01900000-0000-7000-8000-0000000000aa', object: 'passkey', name: 'Old laptop', backup_eligible: false, transports: [], created_at: 1, outdated: true };
  it('marks outdated passkeys and refuses to remove the last sign-in method in plain words', async () => {
    await renderApp('/account', {
      user: makeUser('member'),
      handler: (c) => {
        if (c.path === '/v1/me') return [200, makeUser('member')];
        if (c.path === '/v1/me/passkeys' && c.method === 'GET') return list([passkey]);
        if (c.path === `/v1/me/passkeys/${passkey.id}`) return [409, { error: { code: 'last_sign_in_method', message: 'x', type: 'invalid_request_error', param: null } }];
        return undefined;
      },
    });
    expect(await screen.findByText('Old address')).toBeTruthy();
    expect(screen.getByText(/earlier address/)).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Remove Old laptop' }));
    expect(await screen.findByText(/only way to sign in/)).toBeTruthy();
  });

  it('hides sections whose method is off', async () => {
    await renderApp('/account', {
      user: makeUser('member'),
      handler: (c) => {
        if (c.path === '/v1/me') return [200, makeUser('member')];
        if (c.path === '/v1/me/passkeys') return [403, { error: { code: 'feature_disabled', message: 'off', type: 'permission_error', param: null } }];
        return undefined;
      },
    });
    await screen.findByRole('heading', { name: 'Two-step sign-in' });
    expect(screen.queryByRole('heading', { name: 'Passkeys' })).toBeNull();
    expect(screen.queryByRole('heading', { name: 'Linked sign-ins' })).toBeNull();
  });

  it('sets up an authenticator app and shows the recovery codes once', async () => {
    const { calls } = await renderApp('/account', {
      user: makeUser('member'),
      handler: (c) => {
        if (c.path === '/v1/me') return [200, makeUser('member')];
        if (c.path === '/auth/totp/setup') return [200, { secret: 'JBSWY3DPEHPK3PXP', otpauth_uri: 'otpauth://totp/x', digits: 6, period: 30 }];
        if (c.path === '/auth/totp/enable') return [200, { codes: ['aaaa-bbbb', 'cccc-dddd'] }];
        return undefined;
      },
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Set up an authenticator app' }));
    expect(await screen.findByText('JBSWY3DPEHPK3PXP')).toBeTruthy();
    await userEvent.type(screen.getByLabelText('Code from the app'), '123456');
    await userEvent.click(screen.getByRole('button', { name: 'Turn on' }));
    expect(await screen.findByText('aaaa-bbbb')).toBeTruthy();
    expect(calls.find((c) => c.path === '/auth/totp/enable')?.body).toEqual({ code: '123456' });
  });
});
