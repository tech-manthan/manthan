import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { apiError, list, makeUser, plan, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import type { FlagView, Invite, WaitlistEntry } from '../../lib/api/types';

afterEach(() => vi.unstubAllGlobals());

const me = makeUser('admin');
const flag = (key: string, over: Partial<FlagView>): FlagView => ({
  key, type: 'bool', default: true, value: true, source: 'default', override: null, scopes: ['global'], client_visible: true,
  restart_required: false, pending_restart: false, description: '', ...over,
});
const FLAGS: Record<string, FlagView> = {
  'auth.signup.mode': flag('auth.signup.mode', { type: 'enum', allowed: ['open', 'approval', 'invite_only', 'closed'], default: 'invite_only', value: 'invite_only', source: 'file' }),
  'auth.signup.email_domains_allow': flag('auth.signup.email_domains_allow', { type: 'list', default: [], value: [] }),
  'auth.waitlist.enabled': flag('auth.waitlist.enabled', {}),
  'auth.invites.enabled': flag('auth.invites.enabled', {}),
  'plans.invited': flag('plans.invited', { type: 'string', default: 'member', value: 'member' }),
  'plans.open_signup': flag('plans.open_signup', { type: 'string', default: 'member', value: 'member' }),
};
const inv: Invite = {
  id: 'inv_1', object: 'invite', code_hint: 'q7Fk', role: 'member', plan: 'member', max_uses: 1, uses_count: 0, email: 'sam@x.test', note: '',
  source: 'admin', created_by: null, created_at: 1, expires_at: null, revoked_at: null, status: 'active',
};
const wl: WaitlistEntry = {
  id: 'wl_1', object: 'waitlist_entry', email: 'ravi@x.test', display_name: 'Ravi', message: 'Data team.', status: 'pending', created_at: 1,
  decided_at: null, decided_by: null, decision_note: null, invite_id: null,
};

function server(extra?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const r = extra?.(c);
    if (r) return r;
    const m = /^\/admin\/flags\/([^/]+)$/.exec(c.path);
    if (m && c.method === 'GET') return FLAGS[m[1]!] ? [200, FLAGS[m[1]!]] : apiError(404, 'flag_not_found', 'No such flag.');
    if (c.path === '/admin/invites' && c.method === 'GET') return list([inv]);
    if (c.path === '/admin/waitlist') return list([wl]);
    if (c.path === '/admin/plans' && c.method === 'GET') return list([{ ...plan, builtin: true, users_count: 3 }, { ...plan, id: 'pln_2', name: 'pro', display_name: 'Pro', builtin: false, users_count: 1 }]);
    return undefined;
  };
}

describe('invites and waitlist', () => {
  it('sets the sign-up mode with a flag override', async () => {
    const { calls } = await renderApp('/admin/people/invites', {
      user: me,
      handler: server((c) => (c.method === 'PUT' ? [200, { ...FLAGS['auth.signup.mode'], value: 'approval', source: 'override' }] : undefined)),
    });
    await userEvent.click(await screen.findByRole('radio', { name: /Ask to join/ }));
    const fs = screen.getByRole('group', { name: 'Sign-up mode' });
    await userEvent.click(fs.querySelector('button')!);
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT')).toMatchObject({ path: '/admin/flags/auth.signup.mode/override', body: { value: 'approval' } }));
    expectAccessible();
  });

  it('revokes an invite after confirming', async () => {
    const { calls } = await renderApp('/admin/people/invites', { user: me, handler: server((c) => (c.method === 'DELETE' ? [204, null] : undefined)) });
    await userEvent.click(await screen.findByRole('button', { name: 'Revoke invite …q7Fk' }));
    await userEvent.click(screen.getByRole('button', { name: 'Revoke invite' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/admin/invites/inv_1')).toBe(true));
  });

  it('lets a waiting person in with the chosen plan, or turns them down', async () => {
    const { calls } = await renderApp('/admin/people/invites', {
      user: me,
      handler: server((c) => (c.method === 'POST' && c.path.startsWith('/admin/waitlist/') ? [200, { ...wl, status: 'approved' }] : undefined)),
    });
    expect(await screen.findByText('“Data team.”')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Let ravi@x.test in' }));
    await userEvent.selectOptions(screen.getByLabelText('Plan'), 'pro');
    await userEvent.click(screen.getByRole('button', { name: 'Let them in' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/admin/waitlist/wl_1/approve')?.body).toEqual({ plan: 'pro' }));
    await userEvent.click(screen.getByRole('button', { name: 'Turn down ravi@x.test' }));
    await userEvent.click(screen.getByRole('button', { name: 'Turn down' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/admin/waitlist/wl_1/deny')?.body).toEqual({ note: '' }));
  });
});

describe('plans', () => {
  it('creates a plan with the typed limits', async () => {
    const { calls } = await renderApp('/admin/people/plans', { user: me, handler: server((c) => (c.method === 'POST' ? [201, plan] : undefined)) });
    await userEvent.click(await screen.findByRole('button', { name: 'New plan' }));
    await userEvent.type(screen.getByLabelText(/^Plan id/), 'pro2');
    await userEvent.type(screen.getByLabelText(/^Name/), 'Pro 2');
    const rpm = screen.getByLabelText(/^Requests a minute/);
    await userEvent.clear(rpm);
    await userEvent.type(rpm, '120');
    const models = screen.getByLabelText(/^Models/);
    await userEvent.clear(models);
    await userEvent.type(models, 'main-chat, embed');
    await userEvent.click(screen.getByRole('button', { name: 'Create plan' }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST')?.body).toMatchObject({ name: 'pro2', display_name: 'Pro 2', rpm: 120, allowed_models: ['main-chat', 'embed'], priority_max: 'interactive' }),
    );
  });

  it('refuses a bad plan name without calling the server', async () => {
    const { calls } = await renderApp('/admin/people/plans', { user: me, handler: server() });
    await userEvent.click(await screen.findByRole('button', { name: 'New plan' }));
    await userEvent.type(screen.getByLabelText(/^Plan id/), 'Pro Plan');
    await userEvent.type(screen.getByLabelText(/^Name/), 'Pro');
    await userEvent.click(screen.getByRole('button', { name: 'Create plan' }));
    expect((await screen.findByRole('alert')).textContent).toContain('lowercase');
    expect(calls.some((c) => c.method === 'POST')).toBe(false);
  });

  it('edits with PATCH and explains plan_in_use on delete; built-in plans have no Delete', async () => {
    const { calls } = await renderApp('/admin/people/plans', {
      user: me,
      handler: server((c) => (c.method === 'PATCH' ? [200, plan] : c.method === 'DELETE' ? apiError(409, 'plan_in_use', 'This plan still has users.') : undefined)),
    });
    await screen.findByRole('button', { name: 'Edit plan pro' });
    expect(screen.queryByRole('button', { name: 'Delete plan member' })).toBeNull();
    expectAccessible();
    await userEvent.click(screen.getByRole('button', { name: 'Edit plan pro' }));
    expect(screen.queryByLabelText(/^Plan id/)).toBeNull();
    const tpd = screen.getByLabelText(/^Tokens a day/);
    await userEvent.clear(tpd);
    await userEvent.type(tpd, '5000');
    await userEvent.click(screen.getByRole('button', { name: 'Save plan' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')).toMatchObject({ path: '/admin/plans/pln_2', body: { tokens_per_day: 5000 } }));
    expect(calls.find((c) => c.method === 'PATCH')?.body).not.toHaveProperty('name');
    await userEvent.click(screen.getByRole('button', { name: 'Delete plan pro' }));
    await userEvent.click(screen.getByRole('button', { name: 'Delete plan' }));
    expect((await screen.findByRole('alert')).textContent).toContain('Move its users to another plan first');
  });
});
