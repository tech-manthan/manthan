import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBaseForTests } from '../../lib/base';
import { session } from '../../lib/session.svelte';
import { byText, fakeApi, list, makeUser, render, setValue, settle, submit } from '../../test/harness';
import FlagDetail from './FlagDetail.svelte';
import Audit from './Audit.svelte';

const flag = {
  key: 'features.vision', type: 'bool', default: false, value: false, source: 'default', override: null,
  scopes: ['global', 'role', 'plan', 'user', 'percent'], client_visible: true, restart_required: false,
  pending_restart: false, description: 'Images in chat.', rules: [],
};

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

describe('FlagDetail', () => {
  it('leaves priority out of a new rule when the field is cleared', async () => {
    const calls = fakeApi((c) => {
      if (c.path === '/admin/flags/features.vision' && c.method === 'GET') return [200, flag];
      if (c.path === '/admin/flags/features.vision/history') return list([]);
      if (c.path === '/admin/flags/features.vision/rules' && c.method === 'POST')
        return [201, { id: 'rul_1', flag: flag.key, priority: 100, match: { roles: ['admin'] }, value: true, enabled: true, description: '', source: 'db', created_by: null, created_at: 1, updated_at: 1 }];
      return undefined;
    });
    view = render(FlagDetail, { flagKey: 'features.vision' });
    await settle();
    setValue(view.target.querySelector('#r-value'), 'true');
    setValue(view.target.querySelector('#r-priority'), '');
    submit(view.target.querySelector('#r-value')?.closest('form'));
    await settle();
    const post = calls.find((c) => c.method === 'POST');
    expect(post).toBeDefined();
    expect(post?.body).not.toHaveProperty('priority');
    expect(JSON.stringify(post?.body)).not.toContain('null');
  });

  it('refuses a dot-only key without calling the server', async () => {
    const calls = fakeApi(() => undefined);
    view = render(FlagDetail, { flagKey: '..' });
    await settle();
    expect(calls).toHaveLength(0);
    expect(view.target.querySelector('[role="alert"]')?.textContent).toContain('not a valid flag key');
  });
});

describe('Audit', () => {
  it('"Load more" pages through the submitted filter', async () => {
    const entry = { id: 'aud_1', occurred_at: 1, actor_kind: 'user', actor_user_id: 'usr_1', actor_api_key_id: null, action: 'auth.login.success', target_kind: 'user', target_id: 'usr_1', outcome: 'success', ip: '', user_agent: '', request_id: 'req_1', details: {} };
    const calls = fakeApi((c) => (c.path === '/admin/audit' ? list([{ ...entry, id: `aud_${calls.length}` }], true, `aud_${calls.length}`) : undefined));
    view = render(Audit);
    await settle();
    setValue(view.target.querySelector('#a-action'), 'auth.');
    submit(view.target.querySelector<HTMLFormElement>('form.filters'));
    await settle();
    setValue(view.target.querySelector('#a-action'), 'flag.');
    byText(view.target, 'button', 'Load more').click();
    await settle();
    const last = calls.at(-1);
    expect(last?.query.get('after')).toBeTruthy();
    expect(last?.query.get('action')).toBe('auth.');
  });
});
