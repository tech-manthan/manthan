import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBaseForTests } from '../../lib/base';
import { session } from '../../lib/session.svelte';
import { apiError, byText, check, fakeApi, list, makeUser, plan, render, setValue, settle, submit } from '../../test/harness';
import Users from './Users.svelte';

const pro = { ...plan, id: 'pln_2', name: 'pro', display_name: 'Pro' };
const alice = { ...makeUser('member', { id: 'usr_a', email: 'alice@x.test' }), signup_source: 'invite', invited_by: null, deleted_at: null, updated_at: 1, active_api_keys: 0 };
const bob = { ...alice, id: 'usr_b', email: 'bob@x.test' };

let view: ReturnType<typeof render> | null = null;
beforeEach(() => {
  setBaseForTests('/ui');
  session.user = makeUser('admin');
  vi.stubGlobal('confirm', vi.fn(() => true));
});
afterEach(() => {
  view?.destroy();
  view = null;
  vi.unstubAllGlobals();
});

function server(extra: (c: import('../../test/harness').Call) => [number, unknown] | undefined = () => undefined) {
  return fakeApi((c) => {
    const r = extra(c);
    if (r) return r;
    if (c.path === '/admin/plans') return list([plan, pro]);
    if (c.path === '/admin/users' && c.method === 'GET') return c.query.get('after') ? list([bob]) : list([alice], true, 'usr_a');
    return undefined;
  });
}

describe('Users page', () => {
  it('changing role or plan sends nothing until Save, then one PATCH with both fields', async () => {
    const calls = server((c) => (c.method === 'PATCH' ? [200, { ...alice, role: 'admin', plan: pro }] : undefined));
    view = render(Users);
    await settle();
    setValue(view.target.querySelector('select[aria-label="Role of alice@x.test"]'), 'admin');
    setValue(view.target.querySelector('select[aria-label="Plan of alice@x.test"]'), 'pro');
    await settle();
    expect(calls.filter((c) => c.method === 'PATCH')).toHaveLength(0);
    byText(view.target, 'button', 'Save').click();
    await settle();
    const patches = calls.filter((c) => c.method === 'PATCH');
    expect(patches).toHaveLength(1);
    expect(patches[0]?.path).toBe('/admin/users/usr_a');
    expect(patches[0]?.body).toEqual({ role: 'admin', plan: 'pro' });
  });

  it('shows the last-admin error clearly', async () => {
    server((c) =>
      c.method === 'DELETE' ? apiError(422, 'invalid_state_change', 'The last active admin cannot be removed.') : undefined,
    );
    view = render(Users);
    await settle();
    view.target.querySelector<HTMLButtonElement>('button[aria-label="Delete alice@x.test"]')?.click();
    await settle();
    const alert = view.target.querySelector('[role="alert"]')?.textContent ?? '';
    expect(alert).toContain('The last active admin cannot be removed.');
    expect(alert).toContain('last active admin');
  });

  it('"Load more" uses the submitted filters, not ones edited since', async () => {
    const calls = server();
    view = render(Users);
    await settle();
    setValue(view.target.querySelector('#u-q'), 'ali');
    submit(view.target.querySelector<HTMLFormElement>('form.filters'));
    await settle();
    setValue(view.target.querySelector('#u-q'), 'changed-but-not-submitted');
    byText(view.target, 'button', 'Load more').click();
    await settle();
    const more = calls.filter((c) => c.path === '/admin/users' && c.query.get('after'));
    expect(more).toHaveLength(1);
    expect(more[0]?.query.get('q')).toBe('ali');
  });

  it('creates a user with the chosen role, plan and options', async () => {
    const calls = server((c) => (c.method === 'POST' && c.path === '/admin/users' ? [201, { ...alice, email: 'new@x.test' }] : undefined));
    view = render(Users);
    await settle();
    byText(view.target, 'button', 'New user').click();
    await settle();
    setValue(view.target.querySelector('#cu-email'), 'new@x.test');
    setValue(view.target.querySelector('#cu-plan'), 'pro');
    check(view.target.querySelector('#cu-email')?.closest('form')?.querySelectorAll<HTMLInputElement>('input[type=checkbox]')[1] ?? null, true);
    submit(view.target.querySelector('#cu-email')?.closest('form'));
    await settle();
    const post = calls.find((c) => c.method === 'POST' && c.path === '/admin/users');
    expect(post?.body).toEqual({ email: 'new@x.test', role: 'member', plan: 'pro', send_reset_link: true, email_verified: true });
  });
});
