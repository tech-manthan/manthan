import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { makeUser, renderApp, screen, waitFor } from '../../test/harness';
import { normaliseUserCode } from './Device';

afterEach(() => vi.unstubAllGlobals());

const lookup = { user_code: 'WDJB-MJHT', client_id: 'manthan-cli', status: 'pending', ip: '100.64.0.2', created_at: 1, expires_at: 2_000_000_000 };
const handler = (c: { path: string }) => {
  if (c.path === '/auth/device/lookup') return [200, lookup] as [number, unknown];
  if (c.path === '/auth/device/approve') return [200, { status: 'approved' }] as [number, unknown];
  return undefined;
};

describe('device sign-in', () => {
  it('device_page_does_not_prefill_code_for_admin', async () => {
    await renderApp('/device?user_code=WDJB-MJHT', { user: makeUser('admin'), handler });
    const input = (await screen.findByLabelText('Code')) as HTMLInputElement;
    expect(input.value).toBe('');
    expect(screen.getByTestId('admin-no-prefill')).toBeTruthy();
  });

  it('pre-fills the code for members', async () => {
    await renderApp('/device?user_code=WDJB-MJHT', { user: makeUser('member'), handler });
    expect(((await screen.findByLabelText('Code')) as HTMLInputElement).value).toBe('WDJB-MJHT');
  });

  it('device_page_shows_phishing_warning', async () => {
    await renderApp('/device', { user: makeUser('member'), handler });
    expect((await screen.findByTestId('device-warning')).textContent).toMatch(/Warning/);
    await userEvent.type(screen.getByLabelText('Code'), 'wdjbmjht');
    await userEvent.click(screen.getByRole('button', { name: 'Continue' }));
    await screen.findByRole('heading', { name: /Allow/ });
    expect(screen.getByTestId('device-warning')).toBeTruthy();
  });

  it('looks up the code, then approves it', async () => {
    const { calls } = await renderApp('/device', { user: makeUser('member'), handler });
    await userEvent.type(await screen.findByLabelText('Code'), 'wdjb mjht');
    await userEvent.click(screen.getByRole('button', { name: 'Continue' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Allow' }));
    await screen.findByRole('heading', { name: 'You’re signed in' });
    expect(calls.find((c) => c.path === '/auth/device/lookup')?.query.get('user_code')).toBe('WDJB-MJHT');
    expect(calls.find((c) => c.path === '/auth/device/approve')?.body).toEqual({ user_code: 'WDJB-MJHT', decision: 'approve' });
  });

  it('can refuse it', async () => {
    const { calls } = await renderApp('/device', { user: makeUser('member'), handler });
    await userEvent.type(await screen.findByLabelText('Code'), 'WDJB-MJHT');
    await userEvent.click(screen.getByRole('button', { name: 'Continue' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Don’t allow' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/auth/device/approve')?.body).toMatchObject({ decision: 'deny' }));
  });

  it('normalises codes', () => {
    expect(normaliseUserCode(' wdjb mjht ')).toBe('WDJB-MJHT');
    expect(normaliseUserCode('wdjb-mjht')).toBe('WDJB-MJHT');
  });
});
