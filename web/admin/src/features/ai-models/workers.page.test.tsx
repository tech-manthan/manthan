import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import type { Worker } from '../../lib/api/types';
import { kvText, workerState } from './Workers';

afterEach(() => vi.unstubAllGlobals());

const now = Math.floor(Date.now() / 1000);

function worker(name: string, over: Partial<Worker> = {}): Worker {
  return {
    id: `wrk_${name}`, object: 'worker', name, engine: 'vllm', base_url: `http://${name}.example:8000/v1`, status: 'ready',
    models: ['qwen3-8b'], active: 2, queued: 1, kv_cache_usage: 0.42, loras: [], routable: true, version: '0.11.0',
    registered_at: now - 3600, last_seen_at: now - 5, ...over,
  };
}

function server(workers: Worker[], extra?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const r = extra?.(c);
    if (r) return r;
    if (c.path === '/admin/workers' && c.method === 'GET') return list(workers);
    return undefined;
  };
}

const admin = makeUser('admin');

describe('workers page', () => {
  it('shows each worker with engine, address, models, state and load', async () => {
    const down = worker('gpu-b', { status: 'down', routable: false, active: 0, queued: 0, kv_cache_usage: null, last_seen_at: now - 600 });
    await renderApp('/admin/models/workers', { user: admin, handler: server([worker('gpu-a'), down]) });
    expect(await screen.findByRole('heading', { name: 'gpu-a' })).toBeTruthy();
    const cards = screen.getAllByTestId('worker-card');
    expect(cards).toHaveLength(2);
    expect(cards[0]!.textContent).toContain('vLLM 0.11.0');
    expect(cards[0]!.textContent).toContain('http://gpu-a.example:8000/v1');
    expect(cards[0]!.textContent).toContain('qwen3-8b');
    expect(cards[0]!.textContent).toContain('42%');
    expect(cards[0]!.textContent).toContain('Ready');
    expect(cards[0]!.textContent).toContain('just now');
    expect(cards[1]!.textContent).toContain('Down');
    expect(cards[1]!.textContent).toContain('10 minutes ago');
    expect(screen.getByText('1 of 2 workers taking requests.')).toBeTruthy();
    expect(screen.getByRole('link', { name: 'Workers' }).getAttribute('aria-current')).toBe('page');
    expectAccessible();
  });

  it('removes a worker only after confirmation', async () => {
    const { calls } = await renderApp('/admin/models/workers', {
      user: admin,
      handler: server([worker('gpu-a')], (c) => (c.method === 'DELETE' ? [204, null] : undefined)),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Remove gpu-a' }));
    expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
    await userEvent.click(await screen.findByRole('button', { name: 'Remove worker' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'DELETE')?.path).toBe('/admin/workers/wrk_gpu-a'));
  });

  it('shows an empty state that links to the GPU worker guide', async () => {
    await renderApp('/admin/models/workers', { user: admin, handler: server([]) });
    expect(await screen.findByRole('heading', { name: 'No workers yet' })).toBeTruthy();
    expect(screen.getByRole('link', { name: 'Set up a GPU worker' }).getAttribute('href')).toBe('/docs/admin/gpu-worker/');
  });

  it('shows an error state with a retry', async () => {
    await renderApp('/admin/models/workers', {
      user: admin,
      handler: (c) => (c.path === '/admin/workers' ? [404, { error: { message: 'Not found.', type: 'invalid_request_error', code: 'not_found', param: null } }] : undefined),
    });
    expect(await screen.findByRole('heading', { name: 'The workers list did not load' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Try again' })).toBeTruthy();
  });

  it('is for admins only', async () => {
    await renderApp('/admin/models/workers', { user: makeUser('member'), handler: server([worker('gpu-a')]) });
    await waitFor(() => expect(screen.queryByRole('heading', { name: 'gpu-a' })).toBeNull());
    expect(screen.queryByTestId('worker-card')).toBeNull();
  });

  it('describes state and KV cache use in words', () => {
    expect(workerState(worker('a', { status: 'draining' }))).toBe('Finishing its requests');
    expect(workerState(worker('a', { routable: false }))).toBe('Not heard from');
    expect(kvText(null)).toBe('–');
    expect(kvText(1.4)).toBe('100%');
  });
});
