import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBaseForTests } from '../../lib/base';
import { session } from '../../lib/session.svelte';
import { panelOrder, record, tracePaths } from '../../lib/live';
import type { AdminModel } from '../../lib/api/types';
import { fakeApi, list, makeUser, render, settle } from '../../test/harness';
import Dashboard from './Dashboard.svelte';

let view: ReturnType<typeof render> | null = null;
beforeEach(() => {
  setBaseForTests('/ui');
  session.user = makeUser('admin');
});
afterEach(() => {
  view?.destroy();
  view = null;
  vi.unstubAllGlobals();
});

function model(id: string, name: string, state: AdminModel['runtime']['state'], total: number, busy: number, queue = 0): AdminModel {
  return {
    id, object: 'model', name, display_name: name, source: 'config', backend: 'llama_server', capabilities: ['chat'],
    path: null, mmproj_path: null, url: null, ctx_size: 8192, parallel: total, max_output_tokens: 2048, memory_estimate_mb: null,
    aliases: [], owned_by: 'manthan',
    effective: { enabled: true, allowed_plans: [], load_mode: 'on_demand', idle_unload: '10m', max_context: 8192 },
    runtime: { state, slots_total: total, slots_busy: busy, queue_depth: queue, loaded_at: null, last_error: null },
    created_at: 1, updated_at: 1,
  };
}

const stats = {
  models: { ready: 1, loading: 0, total: 2 }, active_streams: 2, queued: 1, tokens_today: 1234, requests_today: 9,
  users: { total: 3, active_today: 1 }, checks: { database: 'ok', models: 'not_ready' }, version: '0.1.0', uptime_s: 60,
};

describe('Dashboard live panel', () => {
  it('shows each model working: state in words, busy slots, waiting and tokens today', async () => {
    const calls = fakeApi((c) => {
      if (c.path === '/admin/models') return list([model('m2', 'embed', 'unloaded', 0, 0), model('m1', 'chat', 'ready', 4, 2, 3)]);
      if (c.path === '/admin/stats') return [200, stats];
      if (c.path === '/admin/usage') return list([{ bucket: 'chat', requests: 5, prompt_tokens: 1000, completion_tokens: 234, errors: 0, cancelled: 0, rejected: 0 }]);
      return undefined;
    });
    view = render(Dashboard);
    await settle();
    const lanes = [...view.target.querySelectorAll('[data-testid="lane"]')];
    expect(lanes.map((l) => l.querySelector('strong')?.textContent)).toEqual(['chat', 'embed']);
    const chat = lanes[0]!.textContent ?? '';
    expect(chat).toContain('Ready');
    expect(chat).toContain('2 of 4');
    expect(chat).toContain('3');
    expect(chat).toContain((1234).toLocaleString());
    expect(lanes[0]!.querySelectorAll('.cell.busy')).toHaveLength(2);
    expect(lanes[1]!.textContent).toContain('Not loaded');
    expect(view.target.querySelector('.pulse')?.textContent).toContain('2 of 4 slots busy, 3 waiting');
    const usage = calls.find((c) => c.path === '/admin/usage');
    expect(usage?.query.get('group_by')).toBe('model');
    // Status is text, not colour alone.
    expect(view.target.querySelector('.checks')?.textContent).toContain('not_ready');
  });

  it('says so when there are no models, and when polling fails', async () => {
    let fail = false;
    fakeApi((c) => {
      if (c.path === '/admin/models') return fail ? [500, { error: { message: 'Database unavailable.', type: 'server_error', code: null, param: null } }] : list([]);
      if (c.path === '/admin/stats') return [200, stats];
      return list([]);
    });
    view = render(Dashboard);
    await settle();
    expect(view.target.querySelector('.instrument-empty')?.textContent).toContain('No models yet');
    view.destroy();
    fail = true;
    view = render(Dashboard);
    await settle();
    expect(view.target.querySelector('.pulse')?.textContent).toContain('Not updating: Database unavailable.');
  });
});

describe('live helpers', () => {
  it('keeps a bounded history of busy fractions per model', () => {
    let h = new Map<string, number[]>();
    for (let i = 0; i < 5; i++) h = record(h, [model('a', 'a', 'ready', 4, i % 5)], 3);
    expect(h.get('a')).toEqual([0.5, 0.75, 1]);
    h = record(h, [model('b', 'b', 'unloaded', 0, 0)], 3);
    expect([...h.keys()]).toEqual(['b']);
    expect(h.get('b')).toEqual([0]);
  });

  it('draws the strip chart right-aligned inside the box', () => {
    expect(tracePaths([])).toEqual({ line: '', area: '' });
    const { line, area } = tracePaths([0, 1], 3);
    expect(line).toBe('M50.00,38.00L100.00,4.00');
    expect(area.endsWith('L100,38L50.00,38Z')).toBe(true);
    expect(tracePaths([0.5], 3).line).toBe('M50.00,21.00L100.00,21.00');
  });

  it('orders working models first', () => {
    const order = panelOrder([model('1', 'z', 'unloaded', 0, 0), model('2', 'b', 'loading', 0, 0), model('3', 'a', 'ready', 1, 0)]);
    expect(order.map((m) => m.name)).toEqual(['a', 'b', 'z']);
  });
});
