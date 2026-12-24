import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import { model } from '../../test/fixtures';
import type { FlagView } from '../../lib/api/types';

afterEach(() => vi.unstubAllGlobals());

const budget: FlagView = {
  key: 'models.memory_budget_mb', type: 'int', default: 9216, value: 9216, source: 'default', override: null, scopes: ['global'],
  client_visible: false, restart_required: false, pending_restart: false, description: '',
};

function server(models = [model('main-chat', { state: 'ready', slots_busy: 1 })], extra?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const r = extra?.(c);
    if (r) return r;
    if (c.path === '/admin/models' && c.method === 'GET') return list(models);
    if (c.path === '/admin/model-aliases') return list([{ alias: 'fast', model: 'main-chat', source: 'config', created_at: 1 }]);
    if (c.path === '/admin/flags/models.memory_budget_mb') return [200, budget];
    return undefined;
  };
}

const admin = makeUser('admin');

describe('models page', () => {
  it('shows each model with its state in words, memory and actions', async () => {
    const m = model('main-chat', { state: 'ready', slots_busy: 1 });
    m.memory_estimate_mb = 4096;
    const idle = model('embed', { state: 'unloaded', loaded_at: null, slots_busy: 0 });
    idle.memory_estimate_mb = 1024;
    await renderApp('/admin/models', { user: admin, handler: server([m, idle]) });
    expect(await screen.findByRole('heading', { name: 'main-chat' })).toBeTruthy();
    expect(screen.getByText(/^Answering/)).toBeTruthy();
    expect(screen.getByText(/Not loaded · fits in free memory/)).toBeTruthy();
    expect(screen.getByText(/of the 9.0 GiB model budget/)).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Load embed' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Unload main-chat' })).toBeTruthy();
    expectAccessible();
  });

  it('loads and unloads (force only when asked)', async () => {
    const idle = model('embed', { state: 'unloaded', loaded_at: null, slots_busy: 0 });
    const busy = model('main-chat', { state: 'ready', slots_busy: 2 });
    const { calls } = await renderApp('/admin/models', { user: admin, handler: server([busy, idle], (c) => (c.method === 'POST' ? [202, idle] : undefined)) });
    await userEvent.click(await screen.findByRole('button', { name: 'Load embed' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/admin/models/mdl_embed/load')).toBe(true));
    await userEvent.click(screen.getByRole('button', { name: 'Unload main-chat' }));
    await userEvent.click(await screen.findByRole('checkbox', { name: /Stop the 2 answers/ }));
    await userEvent.click(screen.getByRole('button', { name: 'Unload' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/admin/models/mdl_main-chat/unload')?.body).toEqual({ force: true }));
  });

  it('turns a model off with a PATCH', async () => {
    const { calls } = await renderApp('/admin/models', { user: admin, handler: server(undefined, (c) => (c.method === 'PATCH' ? [200, model('main-chat')] : undefined)) });
    await userEvent.click(await screen.findByRole('switch', { name: 'Apps can use main-chat' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ enabled: false }));
  });

  it('shows the model-unreachable state with the last error as text', async () => {
    await renderApp('/admin/models', { user: admin, handler: server([model('main-chat', { state: 'error', last_error: 'llama-server exited, code 137' })]) });
    const down = await screen.findByTestId('model-down');
    expect(down.textContent).toContain('can’t reach main-chat');
    expect(down.textContent).toContain('llama-server exited, code 137');
    expect(screen.getByRole('button', { name: 'Load it again' })).toBeTruthy();
  });

  it('shows an empty state that leads to the catalog', async () => {
    await renderApp('/admin/models', { user: admin, handler: server([]) });
    expect(await screen.findByRole('heading', { name: 'No models yet' })).toBeTruthy();
    expect(screen.getByRole('link', { name: 'Open the catalog' })).toBeTruthy();
  });

  it('offers no URL, extra_args or openai_compat, and checks the path before sending', async () => {
    const { calls } = await renderApp('/admin/models', { user: admin, handler: server() });
    await userEvent.click(await screen.findByRole('button', { name: 'Add a model' }));
    const form = document.getElementById('m-name')!.closest('form')!;
    expect(form.querySelector('[id*="url"], [name*="url"]')).toBeNull();
    expect(form.textContent).not.toContain('extra_args');
    expect([...form.querySelectorAll<HTMLOptionElement>('#m-backend option')].map((o) => o.value)).toEqual(['llama_server', 'mock']);
    await userEvent.type(screen.getByLabelText(/^Name/), 'qwen3-4b');
    await userEvent.type(screen.getByLabelText(/^File/), '../../etc/passwd');
    await userEvent.click(screen.getByRole('button', { name: 'Add model' }));
    expect((await screen.findByRole('alert')).textContent).toContain('may not leave it');
    expect(calls.some((c) => c.method === 'POST')).toBe(false);
  });

  it('creates a model with what the API accepts', async () => {
    const { calls } = await renderApp('/admin/models', {
      user: admin,
      handler: server(undefined, (c) => (c.method === 'POST' && c.path === '/admin/models' ? [201, model('qwen3-4b')] : undefined)),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Add a model' }));
    await userEvent.type(screen.getByLabelText(/^Name/), 'qwen3-4b');
    await userEvent.type(screen.getByLabelText(/^File/), 'qwen/qwen3-4b.gguf');
    await userEvent.click(screen.getByRole('checkbox', { name: 'Tools' }));
    await userEvent.click(screen.getByRole('button', { name: 'Add model' }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST' && c.path === '/admin/models')?.body).toEqual({
        name: 'qwen3-4b', backend: 'llama_server', capabilities: ['chat', 'tools'], path: 'qwen/qwen3-4b.gguf',
        ctx_size: 8192, parallel: 1, max_output_tokens: 2048, load_mode: 'on_demand', idle_unload: '10m',
      }),
    );
  });

  it('sets an alias with PUT and keeps config aliases read-only', async () => {
    const { calls } = await renderApp('/admin/models', { user: admin, handler: server(undefined, (c) => (c.method === 'PUT' ? [200, { alias: 'quick', model: 'main-chat', source: 'admin', created_at: 1 }] : undefined)) });
    await screen.findByText('fast');
    expect(screen.queryByRole('button', { name: 'Delete alias fast' })).toBeNull();
    const aliasInput = screen.getByLabelText('Alias');
    await userEvent.type(aliasInput, 'main-chat');
    await userEvent.click(screen.getByRole('button', { name: 'Add an alias' }));
    expect((await screen.findByRole('alert')).textContent).toContain('already the name of a model');
    expect(calls.some((c) => c.method === 'PUT')).toBe(false);
    await userEvent.clear(aliasInput);
    await userEvent.type(aliasInput, 'quick');
    await userEvent.click(screen.getByRole('button', { name: 'Add an alias' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT')).toMatchObject({ path: '/admin/model-aliases/quick', body: { model: 'main-chat' } }));
  });
});
