import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBaseForTests } from '../../lib/base';
import { session } from '../../lib/session.svelte';
import { apiError, byText, check, fakeApi, list, makeUser, render, setValue, settle, submit, type Call } from '../../test/harness';
import type { CatalogRepo, Download } from '../../lib/api/types';
import Catalog from './Catalog.svelte';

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

const curated = {
  object: 'curated_model', repo: 'ggml-org/Qwen3-0.6B-GGUF', file: 'Qwen3-0.6B-Q8_0.gguf', name: 'qwen3-0.6b',
  display_name: 'Qwen3 0.6B', description: 'Small chat model', capabilities: ['chat', 'completions'], license: 'apache-2.0', size_mb: 610,
};
const repo: CatalogRepo = {
  object: 'catalog_repo', repo: 'ggml-org/Qwen3-0.6B-GGUF', revision: 'main', sha: 'a'.repeat(40), gated: false,
  license: 'apache-2.0', license_name: null, license_link: null, memory_budget_mb: 9216, ctx_size: 8192,
  variants: [
    { id: 'Qwen3-0.6B-Q8_0.gguf', files: ['Qwen3-0.6B-Q8_0.gguf'], quantization: 'Q8_0', size: 639447744, sha256: ['b'.repeat(64)], shards: 1, memory_estimate_mb: 1003, fits: true, complete: true },
    { id: 'Big-00001-of-00002.gguf', files: ['Big-00001-of-00002.gguf'], quantization: 'F16', size: 20e9, sha256: ['c'.repeat(64)], shards: 2, memory_estimate_mb: 24000, fits: false, complete: false },
  ],
  mmproj: [], other_files: 2,
};
function job(over: Partial<Download> = {}): Download {
  return {
    id: 'dl_1', object: 'model_download', source: 'huggingface', repo: repo.repo, revision: repo.sha, files: [],
    model_name: 'qwen3-0.6b', status: 'running', bytes_total: 1000, bytes_done: 250, error: null, license: 'apache-2.0',
    license_accepted: true, load: false, model_id: null, created_by: 'usr_self', created_at: 1, updated_at: 1, finished_at: null, ...over,
  };
}
const ollamaOn = { object: 'list', dir_found: true, data: [{
  object: 'ollama_model', ollama_name: 'qwen3', tag: '0.6b', namespace: 'library', size: 5e8, digest: 'sha256:' + 'd'.repeat(64),
  projector: null, license: 'Apache License\nVersion 2.0', format: 'gguf', gguf_version: 3, architecture: 'qwen3', compatible: true, note: null,
}] };

function handler(state: { jobs: Download[] }, extra?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const out = extra?.(c);
    if (out) return out;
    if (c.path === '/admin/catalog/curated') return list([curated]);
    if (c.path === '/admin/catalog/ollama') return [200, ollamaOn];
    if (c.path === '/admin/catalog/downloads' && c.method === 'GET') return list(state.jobs);
    if (c.path === '/admin/catalog/repos/ggml-org/Qwen3-0.6B-GGUF/files') return [200, repo];
    return undefined;
  };
}

describe('Model catalog', () => {
  it('names the flag instead of showing an error when both halves are off', async () => {
    const calls = fakeApi((c) => {
      if (c.path === '/admin/catalog/curated') return apiError(403, 'feature_disabled', 'Off.', 'models.catalog.enabled');
      if (c.path === '/admin/catalog/ollama') return apiError(403, 'feature_disabled', 'Off.', 'models.ollama.import_enabled');
      return undefined;
    });
    view = render(Catalog);
    await settle();
    const off = [...view.target.querySelectorAll('[data-testid="flag-off"]')].map((e) => e.textContent ?? '');
    expect(off).toHaveLength(2);
    expect(off[0]).toContain('models.catalog.enabled');
    expect(off[1]).toContain('models.ollama.import_enabled');
    expect(view.target.querySelector('[role="alert"]')).toBeNull();
    expect(view.target.querySelector('a.mono')?.getAttribute('href')).toBe('/ui/admin/flags/models.catalog.enabled');
    expect(calls.some((c) => c.path === '/admin/catalog/downloads')).toBe(false);
  });

  it('shows variants with size, estimate and fit; incomplete shards cannot be installed', async () => {
    fakeApi(handler({ jobs: [] }));
    view = render(Catalog);
    await settle();
    setValue(view.target.querySelector('#hf-repo'), 'ggml-org/Qwen3-0.6B-GGUF');
    submit(view.target.querySelector('#hf-repo')?.closest('form'));
    await settle();
    const table = view.target.querySelector('table[aria-labelledby], .sheet table');
    expect(table?.textContent).toContain('Q8_0');
    expect(table?.textContent).toContain('Fits');
    expect(table?.textContent).toContain('Over budget');
    expect(view.target.querySelector<HTMLButtonElement>('button[aria-label="Install Big-00001-of-00002.gguf"]')?.disabled).toBe(true);
    expect(view.target.querySelector('.sheet .facts')?.textContent).toContain('apache-2.0');
  });

  it('refuses a malformed repo id without a request', async () => {
    const calls = fakeApi(handler({ jobs: [] }));
    view = render(Catalog);
    await settle();
    setValue(view.target.querySelector('#hf-repo'), '../admin');
    submit(view.target.querySelector('#hf-repo')?.closest('form'));
    await settle();
    expect(calls.some((c) => c.path.includes('/repos/'))).toBe(false);
    expect(view.target.querySelector('[role="alert"]')?.textContent).toContain('owner/name');
  });

  it('installs a curated model only after the licence box is ticked, and says when it appears', async () => {
    const state = { jobs: [] as Download[] };
    const calls = fakeApi(handler(state, (c) => {
      if (c.path === '/admin/catalog/downloads' && c.method === 'POST') {
        state.jobs = [job({ status: 'queued', bytes_done: 0 })];
        return [202, state.jobs[0]];
      }
      return undefined;
    }));
    view = render(Catalog, { pollMs: 60_000 });
    await settle();
    view.target.querySelector<HTMLButtonElement>('button[aria-label="Install Qwen3 0.6B"]')?.click();
    await settle();
    expect(view.target.querySelector('[data-testid="licence"]')?.textContent).toBe('apache-2.0');
    expect((view.target.querySelector('#in-name') as HTMLInputElement).value).toBe('qwen3-0.6b');
    const go = byText<HTMLButtonElement>(view.target, 'button', 'Download and install');
    expect(go.disabled).toBe(true);
    check(view.target.querySelector('#in-accept'), true);
    await settle();
    submit(go.closest('form'));
    await settle();
    const post = calls.find((c) => c.method === 'POST');
    expect(post?.body).toMatchObject({
      repo: repo.repo, revision: repo.sha, files: ['Qwen3-0.6B-Q8_0.gguf'], name: 'qwen3-0.6b', accept_license: true,
      capabilities: ['chat', 'completions'], ctx_size: 8192, load: false,
    });
    expect(view.target.querySelector('[role="status"].notice')?.textContent).toContain('appears on the Models page once its download completes');
    expect(view.target.textContent).toContain('Queued');
  });

  it('shows the API error next to the form, on the named field', async () => {
    fakeApi(handler({ jobs: [] }, (c) => (c.method === 'POST' ? apiError(409, 'already_exists', 'A model has this name.', 'name') : undefined)));
    view = render(Catalog);
    await settle();
    view.target.querySelector<HTMLButtonElement>('button[aria-label="Install Qwen3 0.6B"]')?.click();
    await settle();
    check(view.target.querySelector('#in-accept'), true);
    await settle();
    submit(view.target.querySelector('#in-accept')?.closest('form'));
    await settle();
    expect(view.target.querySelector('.sheet [role="alert"]')?.textContent).toBe('A model has this name.');
    expect(view.target.querySelector('#in-name')?.getAttribute('aria-invalid')).toBe('true');
  });

  it('polls only while a job is active and the tab is visible, and cancels', async () => {
    const state = { jobs: [job()] };
    const calls = fakeApi(handler(state, (c) => {
      if (c.method === 'DELETE' && c.path === '/admin/catalog/downloads/dl_1') {
        state.jobs = [job({ status: 'cancelled', error: { code: 'cancelled', message: 'Cancelled by an admin.' } })];
        return [200, state.jobs[0]];
      }
      return undefined;
    }));
    const polls = () => calls.filter((c) => c.path === '/admin/catalog/downloads' && c.method === 'GET').length;
    view = render(Catalog, { pollMs: 15 });
    await settle();
    expect(view.target.querySelector('progress')?.getAttribute('value')).toBe('25');
    await new Promise((r) => setTimeout(r, 60));
    await settle();
    expect(polls()).toBeGreaterThan(1);

    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    const hidden = polls();
    await new Promise((r) => setTimeout(r, 60));
    expect(polls()).toBe(hidden);
    vi.restoreAllMocks();

    view.target.querySelector<HTMLButtonElement>('button[aria-label="Cancel download qwen3-0.6b"]')?.click();
    await settle();
    expect(view.target.textContent).toContain('Cancelled');
    const stopped = polls();
    await new Promise((r) => setTimeout(r, 60));
    expect(polls()).toBe(stopped);
  });

  it('imports from Ollama with the licence named, and reports a missing store', async () => {
    const calls = fakeApi(handler({ jobs: [] }, (c) => (c.method === 'POST' ? [202, job({ source: 'ollama', status: 'queued' })] : undefined)));
    view = render(Catalog);
    await settle();
    view.target.querySelector<HTMLButtonElement>('button[aria-label="Import qwen3:0.6b"]')?.click();
    await settle();
    expect(view.target.querySelector('[data-testid="licence"]')?.textContent).toBe('Apache License');
    check(view.target.querySelector('#in-accept'), true);
    await settle();
    submit(view.target.querySelector('#in-accept')?.closest('form'));
    await settle();
    expect(calls.find((c) => c.method === 'POST')).toMatchObject({
      path: '/admin/catalog/ollama/import', body: { ollama_name: 'qwen3', tag: '0.6b', name: 'qwen3-0.6b', accept_license: true },
    });
    view.destroy();

    fakeApi(handler({ jobs: [] }, (c) => (c.path === '/admin/catalog/ollama' ? [200, { object: 'list', dir_found: false, data: [] }] : undefined)));
    view = render(Catalog);
    await settle();
    expect(view.target.querySelector('[data-testid="no-ollama"]')?.textContent).toContain('No Ollama store');
  });
});
