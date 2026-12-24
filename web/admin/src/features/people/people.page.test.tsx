import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { apiError, list, makeUser, plan, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import { key } from '../../test/fixtures';
import type { AdminUser, FlagView } from '../../lib/api/types';

afterEach(() => vi.unstubAllGlobals());

const pro = { ...plan, id: 'pln_2', name: 'pro', display_name: 'Pro' };
const extra = { signup_source: 'invite', invited_by: null, deleted_at: null, updated_at: 1, active_api_keys: 1 };
const alice: AdminUser = { ...makeUser('member', { id: 'usr_a', email: 'alice@x.test', display_name: 'Alice' }), ...extra };
const bob: AdminUser = { ...alice, id: 'usr_b', email: 'bob@x.test', display_name: 'Bob' };
const me = makeUser('admin');
const invitedFlag: FlagView = {
  key: 'plans.invited', type: 'string', default: 'member', value: 'member', source: 'default', override: null, scopes: ['global'],
  client_visible: false, restart_required: false, pending_restart: false, description: '',
};

function server(extraH?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const r = extraH?.(c);
    if (r) return r;
    if (c.path === '/admin/plans') return list([plan, pro]);
    if (c.path === '/admin/users' && c.method === 'GET') return c.query.get('after') ? list([bob]) : list([alice], true, 'usr_a');
    if (c.path === '/admin/waitlist') return list([]);
    if (c.path === '/admin/users/usr_a/api-keys') return list([key({ id: 'key_a' }), key({ id: 'key_old', revoked_at: 5 })]);
    if (c.path === '/admin/flags/plans.invited') return [200, invitedFlag];
    return undefined;
  };
}

async function openAlice() {
  await userEvent.click(await screen.findByRole('button', { name: 'Manage alice@x.test' }));
  return screen.findByRole('dialog');
}

describe('people page', () => {
  it('lists people with role, plan and use today', async () => {
    await renderApp('/admin/people', { user: me, handler: server() });
    expect(await screen.findByText('Alice')).toBeTruthy();
    expect(screen.getByText('alice@x.test')).toBeTruthy();
    expectAccessible();
  });

  it('changing role or plan sends nothing until Save, then one PATCH with both fields', async () => {
    const { calls } = await renderApp('/admin/people', { user: me, handler: server((c) => (c.method === 'PATCH' ? [200, { ...alice, role: 'admin', plan: pro }] : undefined)) });
    await openAlice();
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Role of alice@x.test' }), 'admin');
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Plan of alice@x.test' }), 'pro');
    expect(calls.filter((c) => c.method === 'PATCH')).toHaveLength(0);
    await userEvent.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(calls.filter((c) => c.method === 'PATCH')).toHaveLength(1));
    const p = calls.find((c) => c.method === 'PATCH')!;
    expect(p.path).toBe('/admin/users/usr_a');
    expect(p.body).toEqual({ role: 'admin', plan: 'pro' });
  });

  it('shows the last-admin error clearly', async () => {
    await renderApp('/admin/people', { user: me, handler: server((c) => (c.method === 'DELETE' ? apiError(422, 'invalid_state_change', 'The last active admin cannot be removed.') : undefined)) });
    await openAlice();
    await userEvent.click(screen.getByRole('button', { name: 'Delete alice@x.test' }));
    await userEvent.click(screen.getByRole('button', { name: 'Delete account' }));
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('The last active admin cannot be removed.');
    expect(alert.textContent).toContain('at least one active admin');
  });

  it('revokes only the active keys, sends a reset link and signs out everywhere', async () => {
    const { calls } = await renderApp('/admin/people', {
      user: me,
      handler: server((c) => {
        if (c.path === '/admin/users/usr_a/revoke-sessions') return [200, { revoked: 3 }];
        if (c.path === '/admin/users/usr_a/password-reset') return [202, {}];
        if (c.method === 'DELETE' && c.path.startsWith('/admin/api-keys/')) return [204, null];
        return undefined;
      }),
    });
    await openAlice();
    await userEvent.click(await screen.findByRole('button', { name: 'Revoke all 1 key' }));
    await userEvent.click(screen.getByRole('button', { name: 'Revoke keys' }));
    await waitFor(() => expect(calls.filter((c) => c.method === 'DELETE').map((c) => c.path)).toEqual(['/admin/api-keys/key_a']));
    await userEvent.click(screen.getByRole('button', { name: 'Sign out of every device' }));
    expect(await screen.findByText('Signed out of 3 sessions.')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Send a password reset link' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/admin/users/usr_a/password-reset')).toBe(true));
  });

  it('removes personal data only after the address is typed', async () => {
    const { calls } = await renderApp('/admin/people', { user: me, handler: server((c) => (c.path === '/admin/users/usr_a/anonymise' ? [204, null] : undefined)) });
    await openAlice();
    await userEvent.click(screen.getByRole('button', { name: 'Remove their personal data' }));
    const go = screen.getByRole('button', { name: 'Remove personal data' }) as HTMLButtonElement;
    expect(go.disabled).toBe(true);
    await userEvent.type(screen.getByLabelText('Their email address'), 'alice@x.test');
    await userEvent.click(go);
    await waitFor(() => expect(calls.some((c) => c.path === '/admin/users/usr_a/anonymise')).toBe(true));
  });

  it('"Load more" uses the submitted filters, not ones edited since', async () => {
    const { calls } = await renderApp('/admin/people', { user: me, handler: server() });
    const q = await screen.findByLabelText('Search people');
    await userEvent.type(q, 'ali');
    await userEvent.click(screen.getByRole('button', { name: 'Search' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/admin/users' && c.query.get('q') === 'ali')).toBe(true));
    await userEvent.type(q, '-changed');
    await userEvent.click(await screen.findByRole('button', { name: 'Load more' }));
    await waitFor(() => expect(calls.filter((c) => c.path === '/admin/users' && c.query.get('after'))).toHaveLength(1));
    expect(calls.find((c) => c.path === '/admin/users' && c.query.get('after'))?.query.get('q')).toBe('ali');
  });

  it('creates a user with the chosen role, plan and options', async () => {
    const { calls } = await renderApp('/admin/people', { user: me, handler: server((c) => (c.method === 'POST' && c.path === '/admin/users' ? [201, alice] : undefined)) });
    await userEvent.click(await screen.findByRole('button', { name: 'Add an account' }));
    await userEvent.type(screen.getByLabelText('Email address'), 'new@x.test');
    await userEvent.selectOptions(document.getElementById('cu-plan')!, 'pro');
    await userEvent.click(screen.getByRole('checkbox', { name: /mark it as confirmed/ }));
    await userEvent.click(screen.getByRole('button', { name: 'Add account' }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST' && c.path === '/admin/users')?.body).toEqual({ email: 'new@x.test', role: 'member', plan: 'pro', send_reset_link: true, email_verified: true }),
    );
  });

  it('invites several people with one locked, single-use link each and shows the links once', async () => {
    let n = 0;
    const { calls } = await renderApp('/admin/people', {
      user: me,
      handler: server((c) => {
        if (c.method === 'POST' && c.path === '/admin/invites') {
          n += 1;
          const b = c.body as { email: string };
          return [201, { id: `inv_${n}`, object: 'invite', code_hint: 'AbCd', role: 'member', plan: 'member', max_uses: 1, uses_count: 0, email: b.email, note: '', source: 'admin', created_by: null, created_at: 1, expires_at: null, revoked_at: null, status: 'active', code: `mki_${n}`, url: `/ui/signup#invite=mki_${n}` }];
        }
        return undefined;
      }),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Invite people' }));
    await userEvent.type(screen.getByLabelText('Email addresses'), 'ravi@x.test, ana@x.test');
    await userEvent.click(screen.getByRole('button', { name: 'Make 2 invite links' }));
    await waitFor(() => expect(screen.getAllByTestId('invite-url')).toHaveLength(2));
    const posts = calls.filter((c) => c.method === 'POST' && c.path === '/admin/invites').map((c) => c.body);
    expect(posts).toEqual([
      { role: 'member', plan: 'member', expires_in: '7d', email: 'ravi@x.test', max_uses: 1 },
      { role: 'member', plan: 'member', expires_in: '7d', email: 'ana@x.test', max_uses: 1 },
    ]);
  });

  it('refuses an admin invite without an address', async () => {
    const { calls } = await renderApp('/admin/people', { user: me, handler: server() });
    await userEvent.click(await screen.findByRole('button', { name: 'Invite people' }));
    await userEvent.selectOptions(document.getElementById('inv-role')!, 'admin');
    await userEvent.click(screen.getByRole('button', { name: 'Make an invite link' }));
    expect((await screen.findByRole('alert')).textContent).toContain('needs the person’s email address');
    expect(calls.some((c) => c.method === 'POST')).toBe(false);
  });

  it('shows an empty state when it is just you', async () => {
    await renderApp('/admin/people', { user: me, handler: server((c) => (c.path === '/admin/users' ? list([{ ...alice, id: me.id }]) : undefined)) });
    expect(await screen.findByRole('heading', { name: 'It’s just you so far' })).toBeTruthy();
  });
});
