import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBaseForTests } from '../../lib/base';
import { session } from '../../lib/session.svelte';
import { rangeOf } from '../../lib/range';
import { apiError, byText, check, fakeApi, list, makeUser, plan, render, setValue, settle, submit, type Call } from '../../test/harness';
import Plans from './Plans.svelte';
import Models from './Models.svelte';
import Usage from './Usage.svelte';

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

const memberPlan = { ...plan, builtin: true, users_count: 3, description: '' };
const proPlan = { ...plan, id: 'pln_2', name: 'pro', display_name: 'Pro', builtin: false, users_count: 1, description: '' };

describe('Plans', () => {
  it('creates a plan with the typed limits', async () => {
    const calls = fakeApi((c) => {
      if (c.path === '/admin/plans' && c.method === 'GET') return list([memberPlan]);
      if (c.path === '/admin/plans' && c.method === 'POST') return [201, proPlan];
      return undefined;
    });
    view = render(Plans);
    await settle();
    byText(view.target, 'button', 'New plan').click();
    await settle();
    setValue(view.target.querySelector('#pl-name'), 'pro');
    setValue(view.target.querySelector('#pl-display'), 'Pro');
    setValue(view.target.querySelector('#pl-rpm'), '120');
    setValue(view.target.querySelector('#pl-models'), 'main-chat, embed');
    submit(view.target.querySelector('#pl-name')?.closest('form'));
    await settle();
    const post = calls.find((c) => c.method === 'POST');
    expect(post?.body).toMatchObject({ name: 'pro', display_name: 'Pro', rpm: 120, allowed_models: ['main-chat', 'embed'], priority_max: 'interactive' });
  });

  it('refuses a bad plan name without calling the server', async () => {
    const calls = fakeApi((c) => (c.path === '/admin/plans' && c.method === 'GET' ? list([]) : undefined));
    view = render(Plans);
    await settle();
    byText(view.target, 'button', 'New plan').click();
    await settle();
    setValue(view.target.querySelector('#pl-name'), 'Pro Plan');
    setValue(view.target.querySelector('#pl-display'), 'Pro');
    submit(view.target.querySelector('#pl-name')?.closest('form'));
    await settle();
    expect(calls.some((c) => c.method === 'POST')).toBe(false);
    expect(view.target.querySelector('[role="alert"]')?.textContent).toContain('lowercase');
  });

  it('edits with PATCH and explains plan_in_use on delete; built-in plans have no Delete', async () => {
    const calls = fakeApi((c) => {
      if (c.path === '/admin/plans' && c.method === 'GET') return list([memberPlan, proPlan]);
      if (c.method === 'PATCH') return [200, proPlan];
      if (c.method === 'DELETE') return apiError(409, 'plan_in_use', 'This plan still has users.');
      return undefined;
    });
    view = render(Plans);
    await settle();
    expect(view.target.querySelector('button[aria-label="Delete plan member"]')).toBeNull();
    view.target.querySelector<HTMLButtonElement>('button[aria-label="Edit plan pro"]')?.click();
    await settle();
    expect(view.target.querySelector('#pl-name')).toBeNull();
    setValue(view.target.querySelector('#pl-tpd'), '5000');
    submit(view.target.querySelector('#pl-tpd')?.closest('form'));
    await settle();
    const patch = calls.find((c) => c.method === 'PATCH');
    expect(patch?.path).toBe('/admin/plans/pln_2');
    expect(patch?.body).toMatchObject({ tokens_per_day: 5000 });
    expect(patch?.body).not.toHaveProperty('name');
    view.target.querySelector<HTMLButtonElement>('button[aria-label="Delete plan pro"]')?.click();
    await settle();
    expect(view.target.querySelector('[role="alert"]')?.textContent).toContain('Move its users to another plan first');
  });
});

const model = {
  id: 'mdl_1', object: 'model', name: 'main-chat', display_name: 'Main', source: 'config', backend: 'llama_server',
  capabilities: ['chat'], path: 'm.gguf', mmproj_path: null, url: null, ctx_size: 8192, parallel: 2, max_output_tokens: 1024,
  memory_estimate_mb: 1, aliases: [], owned_by: 'manthan',
  effective: { enabled: true, allowed_plans: ['*'], load_mode: 'always', idle_unload: '10m', max_context: 8192 },
  runtime: { state: 'ready', slots_total: 2, slots_busy: 0, queue_depth: 0, loaded_at: 1, last_error: null },
  created_at: 1, updated_at: 1,
};

function modelServer(extra: (c: Call) => [number, unknown] | undefined = () => undefined): Call[] {
  return fakeApi((c) => {
    const r = extra(c);
    if (r) return r;
    if (c.path === '/admin/models' && c.method === 'GET') return list([model]);
    if (c.path === '/admin/model-aliases') return list([{ alias: 'fast', model: 'main-chat', source: 'config', created_at: 1 }]);
    if (c.path === '/admin/plans') return list([memberPlan]);
    return undefined;
  });
}

describe('Models', () => {
  it('offers no URL, extra_args or openai_compat, and checks the path before sending', async () => {
    const calls = modelServer();
    view = render(Models);
    await settle();
    byText(view.target, 'button', 'Add a model').click();
    await settle();
    const form = view.target.querySelector('#m-name')?.closest('form');
    expect(form?.querySelector('[id*="url"], [name*="url"]')).toBeNull();
    expect(form?.textContent).not.toContain('extra_args');
    expect([...(form?.querySelectorAll<HTMLOptionElement>('#m-backend option') ?? [])].map((o) => o.value)).toEqual(['llama_server', 'mock']);
    setValue(view.target.querySelector('#m-name'), 'qwen3-4b');
    setValue(view.target.querySelector('#m-path'), '../../etc/passwd');
    submit(form);
    await settle();
    expect(calls.some((c) => c.method === 'POST')).toBe(false);
    expect(view.target.querySelector('[role="alert"]')?.textContent).toContain('may not leave it');
  });

  it('creates a model with what the API accepts', async () => {
    const calls = modelServer((c) => (c.method === 'POST' && c.path === '/admin/models' ? [201, { ...model, id: 'mdl_2', name: 'qwen3-4b', source: 'admin' }] : undefined));
    view = render(Models);
    await settle();
    byText(view.target, 'button', 'Add a model').click();
    await settle();
    setValue(view.target.querySelector('#m-name'), 'qwen3-4b');
    setValue(view.target.querySelector('#m-path'), 'qwen/qwen3-4b.gguf');
    check(view.target.querySelector<HTMLInputElement>('input[value="tools"]'), true);
    submit(view.target.querySelector('#m-name')?.closest('form'));
    await settle();
    const post = calls.find((c) => c.method === 'POST' && c.path === '/admin/models');
    expect(post?.body).toEqual({
      name: 'qwen3-4b', backend: 'llama_server', capabilities: ['chat', 'tools'], path: 'qwen/qwen3-4b.gguf',
      ctx_size: 8192, parallel: 1, max_output_tokens: 2048, load_mode: 'on_demand', idle_unload: '10m',
    });
  });

  it('sets an alias with PUT and keeps config aliases read-only', async () => {
    const calls = modelServer((c) => (c.method === 'PUT' ? [200, { alias: 'quick', model: 'main-chat', source: 'admin', created_at: 1 }] : undefined));
    view = render(Models);
    await settle();
    expect(view.target.querySelector('button[aria-label="Delete alias fast"]')).toBeNull();
    setValue(view.target.querySelector('#al-name'), 'main-chat');
    setValue(view.target.querySelector('#al-model'), 'main-chat');
    submit(view.target.querySelector('#al-name')?.closest('form'));
    await settle();
    expect(calls.some((c) => c.method === 'PUT')).toBe(false);
    setValue(view.target.querySelector('#al-name'), 'quick');
    submit(view.target.querySelector('#al-name')?.closest('form'));
    await settle();
    const put = calls.find((c) => c.method === 'PUT');
    expect(put?.path).toBe('/admin/model-aliases/quick');
    expect(put?.body).toEqual({ model: 'main-chat' });
  });
});

describe('Usage', () => {
  it('queries totals and requests for the chosen range, grouping and user', async () => {
    const calls = fakeApi((c) => {
      if (c.path === '/admin/usage') return list([{ bucket: 'usr_1', requests: 2, prompt_tokens: 10, completion_tokens: 5, errors: 0, cancelled: 0, rejected: 0 }]);
      if (c.path === '/admin/usage/events') return list([], true, 'use_1');
      if (c.path === '/admin/models') return list([model]);
      return undefined;
    });
    view = render(Usage);
    await settle();
    setValue(view.target.querySelector('#us-from'), '2026-12-01');
    setValue(view.target.querySelector('#us-to'), '2026-12-07');
    setValue(view.target.querySelector('#us-group'), 'user');
    setValue(view.target.querySelector('#us-user'), 'usr_01abc');
    submit(view.target.querySelector<HTMLFormElement>('form.filters'));
    await settle();
    const agg = calls.filter((c) => c.path === '/admin/usage').at(-1);
    expect(agg?.query.get('group_by')).toBe('user');
    expect(agg?.query.get('user')).toBe('usr_01abc');
    expect(Number(agg?.query.get('to')) - Number(agg?.query.get('from'))).toBeGreaterThan(6 * 86400);
    expect(view.target.textContent).toContain('usr_1');
    setValue(view.target.querySelector('#us-user'), 'someone-else');
    byText(view.target, 'button', 'Load more').click();
    await settle();
    const more = calls.filter((c) => c.path === '/admin/usage/events').at(-1);
    expect(more?.query.get('after')).toBe('use_1');
    expect(more?.query.get('user')).toBe('usr_01abc');
  });

  it('refuses ranges the API refuses', () => {
    expect(rangeOf('2026-12-07', '2026-12-01')).toContain('after');
    expect(rangeOf('2025-01-01', '2026-12-01')).toContain('366');
    expect(typeof rangeOf('2026-01-01', '2026-12-31')).toBe('object');
  });
});
