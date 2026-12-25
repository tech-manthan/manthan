import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import { model } from '../../test/fixtures';
import { rangeOf } from '../../lib/range';
import type { AdminUser } from '../../lib/api/types';

afterEach(() => vi.unstubAllGlobals());

const person: AdminUser = {
  ...makeUser('member', { id: 'usr_1', display_name: 'Priya', email: 'priya@x.test', usage_today: { prompt_tokens: 600, completion_tokens: 400, total_tokens: 1000 } }),
  signup_source: 'invite', invited_by: null, deleted_at: null, updated_at: 1, active_api_keys: 1,
};
const ev = { id: 'use_1', request_id: 'req_1', user_id: 'usr_1', api_key_id: null, model: 'main-chat', requested_model: 'main-chat', endpoint: '/v1/chat/completions', stream: true, priority: 'interactive', status: 'ok', error_code: null, prompt_tokens: 10, completion_tokens: 5, cached_tokens: 0, queue_ms: 0, ttft_ms: 100, duration_ms: 1900, created_at: 1 };

function server(c: Call): [number, unknown] | undefined {
  if (c.path === '/admin/usage') {
    const g = c.query.get('group_by');
    const bucket = g === 'user' ? 'usr_1' : g === 'model' ? 'main-chat' : '2026-12-24';
    return list([{ bucket, requests: 2, prompt_tokens: 10, completion_tokens: 5, errors: 0, cancelled: 0, rejected: 0 }]);
  }
  if (c.path === '/admin/usage/events') return c.query.get('after') ? list([{ ...ev, id: 'use_2' }]) : list([ev], true, 'use_1');
  if (c.path === '/admin/users') return list([person]);
  if (c.path === '/admin/models') return list([model('main-chat')]);
  return undefined;
}

describe('usage page', () => {
  it('shows totals, by model and by person against the daily limit', async () => {
    await renderApp('/admin/usage', { user: makeUser('admin'), handler: server });
    expect((await screen.findAllByText('Priya', { selector: 'td' }))[0]).toBeTruthy();
    expect(screen.getAllByText('main-chat').length).toBeGreaterThan(0);
    expect(screen.getByText('1.9 s', { selector: 'dd' })).toBeTruthy();
    expect(screen.getByText('1,000 / 1,000')).toBeTruthy();
    expect(screen.getByText(/reached their plan’s daily limit/)).toBeTruthy();
    expectAccessible();
  });

  it('switches period and queries the chosen range, model and person; Load more keeps the submitted filter', async () => {
    const { calls } = await renderApp('/admin/usage', { user: makeUser('admin'), handler: server });
    (await screen.findAllByText('Priya', { selector: 'td' }))[0];
    await userEvent.click(screen.getByRole('button', { name: '30 days' }));
    await waitFor(() => {
      const q = calls.filter((c) => c.path === '/admin/usage').at(-1)!.query;
      expect(Number(q.get('to')) - Number(q.get('from'))).toBeGreaterThan(28 * 86400);
    });
    await userEvent.click(screen.getByText('Choose dates, a model or a person'));
    const fromI = screen.getByLabelText('From');
    await userEvent.clear(fromI);
    await userEvent.type(fromI, '2026-12-01');
    const toI = screen.getByLabelText('To');
    await userEvent.clear(toI);
    await userEvent.type(toI, '2026-12-07');
    await userEvent.type(screen.getByLabelText('Person (id or email)'), 'usr_01abc');
    await userEvent.click(screen.getByRole('button', { name: 'Show' }));
    await waitFor(() => expect(calls.filter((c) => c.path === '/admin/usage').at(-1)?.query.get('user')).toBe('usr_01abc'));
    const agg = calls.filter((c) => c.path === '/admin/usage' && c.query.get('group_by') === 'user').at(-1)!;
    expect(Number(agg.query.get('to')) - Number(agg.query.get('from'))).toBeGreaterThan(6 * 86400);
    await userEvent.type(screen.getByLabelText('Person (id or email)'), 'x');
    await userEvent.click(await screen.findByRole('button', { name: 'Load more' }));
    await waitFor(() => expect(calls.filter((c) => c.path === '/admin/usage/events').at(-1)?.query.get('after')).toBe('use_1'));
    expect(calls.filter((c) => c.path === '/admin/usage/events').at(-1)?.query.get('user')).toBe('usr_01abc');
  });

  it('shows organisations and, for a chosen one, its teams while usage dashboards are on', async () => {
    const org = { id: 'org_1', object: 'organization', slug: 'acme', name: 'Acme', plan_id: null, require_mfa: false, budget_tokens_per_month: 50000, budget_alert_percent: 80, members_count: 3, created_at: 1, updated_at: 1 };
    const handler = (c: Call): [number, unknown] | undefined => {
      if (c.path === '/admin/flags/features.usage_dashboards') return [200, { key: 'features.usage_dashboards', type: 'bool', default: false, value: true, source: 'admin', override: null, scopes: [] }];
      if (c.path === '/admin/orgs') return list([org]);
      if (c.path === '/admin/usage' && c.query.get('group_by') === 'org') {
        return list([
          { bucket: 'org_1', requests: 4, prompt_tokens: 100, completion_tokens: 20, errors: 1, cancelled: 0, rejected: 0 },
          { bucket: '', requests: 1, prompt_tokens: 5, completion_tokens: 5, errors: 0, cancelled: 0, rejected: 0 },
        ]);
      }
      if (c.path === '/admin/usage' && c.query.get('group_by') === 'team') {
        return list([{ bucket: 'team_9', requests: 3, prompt_tokens: 90, completion_tokens: 10, errors: 0, cancelled: 0, rejected: 0 }]);
      }
      return server(c);
    };
    const { calls } = await renderApp('/admin/usage', { user: makeUser('admin'), handler });
    expect(await screen.findByText('Acme', { selector: 'td' })).toBeTruthy();
    expect(screen.getByText('Personal use')).toBeTruthy();
    expect(screen.getByText('50k')).toBeTruthy();
    expect(screen.getByText('Choose an organisation above to see its teams.')).toBeTruthy();
    await userEvent.click(screen.getByText('Choose dates, a model or a person'));
    await userEvent.selectOptions(screen.getByLabelText('Organisation'), 'org_1');
    await userEvent.click(screen.getByRole('button', { name: 'Show' }));
    expect(await screen.findByText('team_9')).toBeTruthy();
    const team = calls.filter((c) => c.path === '/admin/usage' && c.query.get('group_by') === 'team').at(-1)!;
    expect(team.query.get('org')).toBe('org_1');
    expect(calls.filter((c) => c.path === '/admin/usage' && c.query.get('group_by') === 'model').at(-1)?.query.get('org')).toBe('org_1');
    expectAccessible();
  });

  it('hides the organisation views while the flag is off', async () => {
    const { calls } = await renderApp('/admin/usage', { user: makeUser('admin'), handler: server });
    (await screen.findAllByText('Priya', { selector: 'td' }))[0];
    expect(screen.queryByText('By organisation')).toBeNull();
    expect(calls.some((c) => c.path === '/admin/orgs')).toBe(false);
  });

  it('refuses ranges the API refuses', () => {
    expect(rangeOf('2026-12-07', '2026-12-01')).toContain('after');
    expect(rangeOf('2025-01-01', '2026-12-01')).toContain('366');
    expect(typeof rangeOf('2026-01-01', '2026-12-31')).toBe('object');
  });
});
