import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBaseForTests } from '../lib/base';
import { session } from '../lib/session.svelte';
import { apiError, byText, fakeApi, list, makeUser, render, settle } from '../test/harness';
import Account from './Account.svelte';
import VerifyEmail from './VerifyEmail.svelte';

let view: ReturnType<typeof render> | null = null;
beforeEach(() => setBaseForTests('/ui'));
afterEach(() => {
  view?.destroy();
  view = null;
  session.user = null;
  vi.unstubAllGlobals();
});

describe('Account', () => {
  it('explains that invites need a verified email on 403 email_not_verified', async () => {
    session.user = makeUser('member', { email_verified: false });
    fakeApi((c) => {
      if (c.path === '/v1/me') return [200, session.user];
      if (c.path === '/v1/me/api-keys') return list([]);
      if (c.path === '/v1/me/invites') return apiError(403, 'email_not_verified', 'Verify your email first.');
      return undefined;
    });
    view = render(Account);
    await settle();
    expect(view.target.querySelector('[data-testid="invites-need-verify"]')).not.toBeNull();
    expect(view.target.querySelector('#inv-email')).toBeNull();
    expect(view.target.querySelector('[role="alert"]')).toBeNull();
  });
});

describe('VerifyEmail', () => {
  it('fetches the user again after a successful verification', async () => {
    session.user = makeUser('member', { email_verified: false });
    window.history.replaceState(null, '', '/ui/verify-email#token=tok123');
    const calls = fakeApi((c) => {
      if (c.path === '/auth/verify-email') return [200, { email_verified: true }];
      if (c.path === '/v1/me') return [200, makeUser('member', { email_verified: true })];
      return undefined;
    });
    view = render(VerifyEmail);
    await settle();
    expect(window.location.hash).toBe('');
    byText(view.target, 'button', 'Verify my email').click();
    await settle();
    expect(calls.find((c) => c.path === '/auth/verify-email')?.body).toEqual({ token: 'tok123' });
    expect(calls.some((c) => c.path === '/v1/me')).toBe(true);
    expect(session.user?.email_verified).toBe(true);
  });
});
