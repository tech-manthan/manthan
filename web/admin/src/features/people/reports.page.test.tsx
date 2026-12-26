import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { apiError, list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import type { FlagView, Report } from '../../lib/api/types';
import { actionsFor, outcomeText } from './Reports';

afterEach(() => vi.unstubAllGlobals());

const admin = makeUser('admin');

const flag = (key: string, over: Partial<FlagView>): FlagView => ({
  key, type: 'bool', default: false, value: false, source: 'default', override: null, scopes: ['role', 'plan', 'user'], client_visible: true,
  restart_required: false, pending_restart: false, description: '', ...over,
});
const FLAGS: Record<string, FlagView> = {
  'abuse.reports.enabled': flag('abuse.reports.enabled', {}),
  'abuse.reports.per_day': flag('abuse.reports.per_day', { type: 'int', default: 10, value: 10 }),
};

function report(id: string, over: Partial<Report> = {}): Report {
  return {
    id, object: 'report', reporter_id: 'usr_bob', target_kind: 'message', target_id: 'msg_1', reason: 'spam', details: 'Link farm',
    status: 'open', action: 'none', note: null, created_at: 1_800_000_000, decided_at: null, target_user_id: 'usr_ann',
    excerpt: 'Buy cheap watches', ...over,
  };
}

function server(reports: Report[], extra?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const r = extra?.(c);
    if (r) return r;
    const m = /^\/admin\/flags\/([^/]+)$/.exec(c.path);
    if (m && c.method === 'GET') return FLAGS[m[1]!] ? [200, FLAGS[m[1]!]] : apiError(404, 'flag_not_found', 'No such flag.');
    if (c.path === '/admin/reports' && c.method === 'GET') return list(reports);
    return undefined;
  };
}

describe('reports page', () => {
  it('lists open reports with what was reported, why and by whom', async () => {
    const share = report('rpt_2', { target_kind: 'share_link', target_id: 'shr_1', reason: 'illegal', details: '', excerpt: 'Weekend plans' });
    const gone = report('rpt_3', { target_kind: 'conversation', target_id: 'cnv_9', excerpt: null, target_user_id: null, reporter_id: null });
    const { calls } = await renderApp('/admin/people/reports', { user: admin, handler: server([report('rpt_1'), share, gone]) });
    const rows = await screen.findAllByTestId('report-row');
    expect(rows).toHaveLength(3);
    expect(rows[0]!.textContent).toContain('Message');
    expect(rows[0]!.textContent).toContain('Buy cheap watches');
    expect(rows[0]!.textContent).toContain('Spam');
    expect(rows[0]!.textContent).toContain('Link farm');
    expect(rows[0]!.textContent).toContain('usr_bob');
    expect(rows[0]!.textContent).toContain('Waiting for a decision');
    expect(rows[1]!.textContent).toContain('Shared link');
    expect(rows[2]!.textContent).toContain('No longer exists');
    expect(rows[2]!.textContent).toContain('erased account');
    expect(calls.find((c) => c.path === '/admin/reports')?.query.get('status')).toBe('open');
    expect(screen.getByRole('link', { name: 'Reports' }).getAttribute('aria-current')).toBe('page');
    expect(screen.getByRole('link', { name: 'How reports work' }).getAttribute('href')).toBe('/docs/admin/abuse-reports/');
    expectAccessible();
  });

  it('filters by state and kind', async () => {
    const { calls } = await renderApp('/admin/people/reports', { user: admin, handler: server([]) });
    expect(await screen.findByText('No reports are waiting.')).toBeTruthy();
    await userEvent.selectOptions(screen.getByLabelText('Show'), 'resolved');
    await userEvent.selectOptions(screen.getByLabelText('What was reported'), 'user');
    await waitFor(() => expect(calls.some((c) => c.path === '/admin/reports' && c.query.get('status') === 'resolved' && c.query.get('kind') === 'user')).toBe(true));
    await userEvent.selectOptions(screen.getByLabelText('Show'), 'all');
    await waitFor(() => expect(calls.some((c) => c.path === '/admin/reports' && c.query.get('status') === null && c.query.get('kind') === 'user')).toBe(true));
  });

  it('revokes a reported link with a note', async () => {
    const share = report('rpt_2', { target_kind: 'share_link', target_id: 'shr_1' });
    const { calls } = await renderApp('/admin/people/reports', {
      user: admin,
      handler: server([share], (c) => (c.method === 'POST' ? [200, { ...share, status: 'resolved', action: 'revoke_share' }] : undefined)),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Act on report rpt_2' }));
    await userEvent.selectOptions(screen.getByLabelText('Action'), 'revoke_share');
    await userEvent.type(screen.getByLabelText('Note for the audit log (optional)'), 'scam');
    await userEvent.click(screen.getByRole('button', { name: 'Revoke the shared link' }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST')).toMatchObject({
        path: '/admin/reports/rpt_2/resolve',
        body: { status: 'resolved', action: 'revoke_share', note: 'scam' },
      }),
    );
    expect(await screen.findByText('Report rpt_2: resolved: link revoked.')).toBeTruthy();
  });

  it('dismisses without an action and shows the server error', async () => {
    const { calls } = await renderApp('/admin/people/reports', {
      user: admin,
      handler: server([report('rpt_1')], (c) => (c.method === 'POST' ? apiError(409, 'already_decided', 'Already decided.') : undefined)),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Dismiss report rpt_1' }));
    expect(screen.queryByLabelText('Action')).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Dismiss report' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ status: 'dismissed', note: '' }));
    expect(await screen.findByText(/Already decided/)).toBeTruthy();
  });

  it('shows the switches that let people report', async () => {
    await renderApp('/admin/people/reports', { user: admin, handler: server([]) });
    expect(await screen.findByText('Let signed-in people report chats, messages, shared links and people')).toBeTruthy();
    expect(screen.getByText('Reports one person may file per day')).toBeTruthy();
  });

  it('is for admins only', async () => {
    await renderApp('/admin/people/reports', { user: makeUser('member'), handler: server([report('rpt_1')]) });
    await waitFor(() => expect(screen.queryByTestId('report-row')).toBeNull());
  });

  it('offers only the actions that fit', () => {
    expect(actionsFor(report('a'))).toEqual(['none', 'disable_user']);
    expect(actionsFor(report('a', { target_kind: 'share_link' }))).toEqual(['none', 'revoke_share', 'disable_user']);
    expect(actionsFor(report('a', { target_kind: 'share_link', excerpt: null, target_user_id: null }))).toEqual(['none']);
    expect(outcomeText({ status: 'resolved', action: 'disable_user' })).toBe('Resolved: account disabled');
    expect(outcomeText({ status: 'dismissed', action: 'none' })).toBe('Dismissed');
  });
});
