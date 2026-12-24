import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { forgetCaptchaLoads } from '../../lib/captcha';
import { apiError, cfg, currentPath, fakeTurnstile, makeUser, renderApp, screen, tokens, waitFor } from '../../test/harness';

afterEach(() => {
  delete window.turnstile;
  forgetCaptchaLoads();
  vi.unstubAllGlobals();
  document.head.querySelectorAll('script').forEach((s) => s.remove());
});

const turnstile = { provider: 'turnstile', site_key: 'site-key-1', script_url: 'https://captcha.example/turnstile/v0/api.js?render=explicit' };

describe('sign in', () => {
  it('signs in and goes to the safe next path', async () => {
    const me = makeUser('member');
    const { calls, history } = await renderApp('/login?next=%2Fui%2Faccount', { handler: (c) => (c.path === '/auth/login' ? tokens(me) : undefined) });
    await userEvent.type(screen.getByLabelText('Email'), 'me@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'pw');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() => expect(currentPath(history)).toBe('/account'));
    expect(calls.find((c) => c.path === '/auth/login')?.body).toMatchObject({ email: 'me@x.test', password: 'pw' });
  });

  it('ignores a next path to another origin', async () => {
    const me = makeUser('member');
    const { history } = await renderApp('/login?next=https%3A%2F%2Fevil.example%2F', { handler: (c) => (c.path === '/auth/login' ? tokens(me) : undefined) });
    await userEvent.type(screen.getByLabelText('Email'), 'me@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'pw');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() => expect(currentPath(history)).toBe('/keys'));
  });

  it('shows the server error in an alert', async () => {
    await renderApp('/login', { handler: (c) => (c.path === '/auth/login' ? apiError(401, 'invalid_credentials', 'Wrong email or password.') : undefined) });
    await userEvent.type(screen.getByLabelText('Email'), 'me@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'pw');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect(await screen.findByRole('alert')).toHaveProperty('textContent', expect.stringContaining('Wrong email or password.'));
  });

  it('login shows the captcha after captcha_failed and sends a fresh token on the next try', async () => {
    const t = fakeTurnstile();
    window.turnstile = t.api;
    let logins = 0;
    const { calls } = await renderApp('/login', {
      config: cfg({ captcha: { ...turnstile, provider: 'off' } }),
      handler: (c) => {
        if (c.path !== '/auth/login') return undefined;
        logins += 1;
        return logins === 1 ? apiError(400, 'captcha_failed', 'CAPTCHA required.') : tokens(makeUser('member'));
      },
    });
    expect(screen.queryByTestId('captcha-box')).toBeNull();
    await userEvent.type(screen.getByLabelText('Email'), 'a@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'pw');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect((await screen.findByRole('alert')).textContent).toContain('CAPTCHA check was missing or not accepted');
    expect(await screen.findByTestId('captcha-box')).toBeTruthy();
    expect(calls.filter((c) => c.path === '/auth/login')[0]?.body).not.toHaveProperty('captcha_token');
    await waitFor(() => expect(t.renders.length).toBe(1));
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    await waitFor(() => expect(calls.filter((c) => c.path === '/auth/login').at(-1)?.body).toMatchObject({ captcha_token: 'tok-1' }));
  });

  it('login says so when the server wants a captcha but reports none', async () => {
    await renderApp('/login', { handler: (c) => (c.path === '/auth/login' ? apiError(400, 'captcha_failed', 'CAPTCHA required.') : undefined) });
    await userEvent.type(screen.getByLabelText('Email'), 'a@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'pw');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect((await screen.findByRole('alert')).textContent).toContain('none is configured');
    expect(document.querySelectorAll('script')).toHaveLength(0);
  });

  it('a signed-in visitor is sent home', async () => {
    const { history } = await renderApp('/login', { user: makeUser('admin') });
    await waitFor(() => expect(currentPath(history)).toBe('/admin'));
  });
});

describe('sign up', () => {
  it('sign-up without a captcha loads no script and sends no token', async () => {
    const { calls } = await renderApp('/signup', { handler: (c) => (c.path === '/auth/signup' ? [202, { status: 'waitlisted' }] : undefined) });
    await screen.findByRole('heading', { name: 'Create your account' });
    expect(document.querySelectorAll('script')).toHaveLength(0);
    expect(screen.queryByTestId('captcha-box')).toBeNull();
    await userEvent.type(screen.getByLabelText('Email'), 'a@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'long-enough-pw');
    await userEvent.click(screen.getByRole('button', { name: 'Create account' }));
    await screen.findByRole('heading', { name: 'You’re on the waitlist' });
    expect(calls.find((c) => c.path === '/auth/signup')?.body).not.toHaveProperty('captcha_token');
  });

  it('sign-up with a captcha waits for the token and sends it', async () => {
    const t = fakeTurnstile();
    window.turnstile = t.api;
    const { calls } = await renderApp('/signup', {
      config: cfg({ captcha: turnstile }),
      handler: (c) => (c.path === '/auth/signup' ? [202, { status: 'waitlisted' }] : undefined),
    });
    await waitFor(() => expect(t.renders).toEqual(['site-key-1']));
    await userEvent.type(screen.getByLabelText('Email'), 'a@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'long-enough-pw');
    await userEvent.click(screen.getByRole('button', { name: 'Create account' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/auth/signup')?.body).toMatchObject({ captcha_token: 'tok-1' }));
  });

  it.each(['new@x.test', 'taken@x.test'])('says check your email for %s, a new or a taken address alike (request 10)', async (email) => {
    const { calls } = await renderApp('/signup', { handler: (c) => (c.path === '/auth/signup' ? [202, { status: 'check_email' }] : undefined) });
    await userEvent.type(await screen.findByLabelText('Email'), email);
    await userEvent.type(screen.getByLabelText('Password'), 'long-enough-pw');
    await userEvent.click(screen.getByRole('button', { name: 'Create account' }));
    await screen.findByRole('heading', { name: 'Check your email' });
    expect(screen.getByText(email)).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Send it again' })).toBeNull();
    expect(calls.some((c) => c.path === '/auth/verify-email/resend')).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Use another email' }));
    await screen.findByRole('heading', { name: 'Create your account' });
  });

  it('still explains 409 email_taken when the server reveals accounts', async () => {
    await renderApp('/signup', { handler: (c) => (c.path === '/auth/signup' ? apiError(409, 'email_taken', 'Taken.') : undefined) });
    await userEvent.type(await screen.findByLabelText('Email'), 'a@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'long-enough-pw');
    await userEvent.click(screen.getByRole('button', { name: 'Create account' }));
    expect((await screen.findByRole('alert')).textContent).toContain('already has an account');
    expect(screen.getByRole('heading', { name: 'Create your account' })).toBeTruthy();
  });

  it('reads the invite from the fragment, clears it and sends it', async () => {
    window.location.hash = '#invite=mki_secret';
    const me = makeUser('member', { email_verified: false });
    const { calls } = await renderApp('/signup#invite=mki_secret', {
      config: cfg({ signup_mode: 'invite_only' }),
      handler: (c) => (c.path === '/auth/signup' ? tokens(me) : undefined),
    });
    await screen.findByText('You’re joining with an invite.');
    await userEvent.type(screen.getByLabelText('Email'), 'a@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'long-enough-pw');
    await userEvent.click(screen.getByRole('button', { name: 'Create account' }));
    await screen.findByRole('heading', { name: 'Check your email' });
    expect(calls.find((c) => c.path === '/auth/signup')?.body).toMatchObject({ invite_code: 'mki_secret' });
    expect(calls.every((c) => !c.query.toString().includes('mki_secret'))).toBe(true);
  });

  it('goes straight to the first key when no verification is needed', async () => {
    const me = makeUser('member');
    const { calls } = await renderApp('/signup', {
      handler: (c) => {
        if (c.path === '/auth/signup') return tokens(me);
        if (c.path === '/v1/me/api-keys' && c.method === 'POST')
          return [201, { id: 'key_1', object: 'api_key', name: 'My laptop', prefix: 'mk_live_ab', key: 'mk_live_abSECRET', scopes: ['inference'], priority: 'interactive', created_at: 1, last_used_at: null, expires_at: null, revoked_at: null }];
        return undefined;
      },
    });
    await userEvent.type(await screen.findByLabelText('Email'), 'a@x.test');
    await userEvent.type(screen.getByLabelText('Password'), 'long-enough-pw');
    await userEvent.click(screen.getByRole('button', { name: 'Create account' }));
    await screen.findByRole('heading', { name: 'You’re in.' });
    await userEvent.click(screen.getByRole('button', { name: 'Create key' }));
    expect((await screen.findByTestId('new-key')).textContent).toBe('mk_live_abSECRET');
    expect(calls.find((c) => c.path === '/v1/me/api-keys')?.body).toMatchObject({ name: 'My laptop' });
  });

  it('offers the waitlist when sign-up is by invitation', async () => {
    const { calls } = await renderApp('/signup', {
      config: cfg({ signup_mode: 'invite_only', waitlist_enabled: true }),
      handler: (c) => (c.path === '/auth/waitlist' ? [202, { status: 'waitlisted' }] : undefined),
    });
    await userEvent.type(await screen.findByLabelText('Email'), 'w@x.test');
    await userEvent.click(screen.getByRole('button', { name: 'Join the waitlist' }));
    await screen.findByRole('heading', { name: 'You’re on the waitlist' });
    expect(calls.find((c) => c.path === '/auth/waitlist')?.body).toMatchObject({ email: 'w@x.test' });
  });

  it('says when sign-up is closed', async () => {
    await renderApp('/signup', { config: cfg({ signup_mode: 'closed' }) });
    expect(await screen.findByRole('heading', { name: 'Sign-up is closed' })).toBeTruthy();
  });
});

describe('email verification and password reset', () => {
  it('confirms only after the button is pressed', async () => {
    window.location.hash = '#token=vt_1';
    const { calls } = await renderApp('/verify-email#token=vt_1', { handler: (c) => (c.path === '/auth/verify-email' ? [204, null] : undefined) });
    await screen.findByRole('heading', { name: 'Confirm your email' });
    expect(calls.some((c) => c.path === '/auth/verify-email')).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Confirm my email' }));
    await screen.findByRole('heading', { name: 'Email confirmed' });
    expect(calls.find((c) => c.path === '/auth/verify-email')?.body).toMatchObject({ token: 'vt_1' });
  });

  it('sends a reset link and says so without revealing whether the account exists', async () => {
    const { calls } = await renderApp('/forgot-password', { handler: (c) => (c.path === '/auth/password/forgot' ? [202, {}] : undefined) });
    await userEvent.type(screen.getByLabelText('Email'), 'who@x.test');
    await userEvent.click(screen.getByRole('button', { name: /Send/ }));
    await screen.findByRole('heading', { name: /Check your email/ });
    expect(calls.find((c) => c.path === '/auth/password/forgot')?.body).toMatchObject({ email: 'who@x.test' });
  });

  it('resets the password with the token from the fragment', async () => {
    window.location.hash = '#token=rt_1';
    const { calls } = await renderApp('/reset-password#token=rt_1', { handler: (c) => (c.path === '/auth/password/reset' ? [204, null] : undefined) });
    await userEvent.type(await screen.findByLabelText('New password'), 'correct horse battery');
    await userEvent.type(screen.getByLabelText('Type it again'), 'correct horse batteryX');
    await userEvent.click(screen.getByRole('button', { name: /Set|Reset|Save/ }));
    expect((await screen.findByRole('alert')).textContent).toContain('do not match');
    await userEvent.clear(screen.getByLabelText('Type it again'));
    await userEvent.type(screen.getByLabelText('Type it again'), 'correct horse battery');
    await userEvent.click(screen.getByRole('button', { name: /Set|Reset|Save/ }));
    await waitFor(() => expect(calls.find((c) => c.path === '/auth/password/reset')?.body).toMatchObject({ token: 'rt_1', new_password: 'correct horse battery' }));
  });
});
