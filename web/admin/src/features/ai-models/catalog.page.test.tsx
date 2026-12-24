import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { act } from '@testing-library/react';
import { apiError, list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import type { CatalogRepo, Download } from '../../lib/api/types';

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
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
const ollamaOn = {
  object: 'list', dir_found: true, data: [{
    object: 'ollama_model', ollama_name: 'qwen3', tag: '0.6b', namespace: 'library', size: 5e8, digest: `sha256:${'d'.repeat(64)}`,
    projector: null, license: 'Apache License\nVersion 2.0', format: 'gguf', gguf_version: 3, architecture: 'qwen3', compatible: true, note: null,
  }],
};

function handler(state: { jobs: Download[] }, extra?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const out = extra?.(c);
    if (out) return out;
    if (c.path === '/admin/catalog/curated') return list([curated]);
    if (c.path === '/admin/catalog/ollama') return [200, ollamaOn];
    if (c.path === '/admin/catalog/downloads' && c.method === 'GET') return list(state.jobs);
    if (c.path === '/admin/catalog/repos/ggml-org/Qwen3-0.6B-GGUF/files') return [200, repo];
    if (c.path === '/admin/models') return list([]);
    return undefined;
  };
}

const admin = makeUser('admin');
const at = '/admin/models/catalog';

describe('model catalog', () => {
  it('names the flag instead of showing an error when both halves are off', async () => {
    const { calls } = await renderApp(at, {
      user: admin,
      handler: (c) => {
        if (c.path === '/admin/catalog/curated') return apiError(403, 'feature_disabled', 'Off.', 'models.catalog.enabled');
        if (c.path === '/admin/catalog/ollama') return apiError(403, 'feature_disabled', 'Off.', 'models.ollama.import_enabled');
        if (c.path === '/admin/models') return list([]);
        return undefined;
      },
    });
    await waitFor(() => expect(screen.getAllByTestId('flag-off')).toHaveLength(2));
    const off = screen.getAllByTestId('flag-off').map((e) => e.textContent ?? '');
    expect(off[0]).toContain('models.catalog.enabled');
    expect(off[1]).toContain('models.ollama.import_enabled');
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByRole('link', { name: 'models.catalog.enabled' }).getAttribute('href')).toBe('/ui/admin/settings/flags/models.catalog.enabled');
    expect(calls.some((c) => c.path === '/admin/catalog/downloads')).toBe(false);
  });

  it('shows files with size, estimate and fit; incomplete shards cannot be installed', async () => {
    await renderApp(at, { user: admin, handler: handler({ jobs: [] }) });
    await userEvent.type(await screen.findByLabelText('Hugging Face repository'), 'ggml-org/Qwen3-0.6B-GGUF');
    await userEvent.click(screen.getByRole('button', { name: 'Check it' }));
    const table = await screen.findByRole('table', { name: /Files in/ });
    expect(table.textContent).toContain('Q8_0');
    expect(table.textContent).toContain('Fits');
    expect(table.textContent).toContain('Over budget');
    expect((screen.getByRole('button', { name: 'Install Big-00001-of-00002.gguf' }) as HTMLButtonElement).disabled).toBe(true);
    expectAccessible();
  });

  it('refuses a malformed repo id without a request', async () => {
    const { calls } = await renderApp(at, { user: admin, handler: handler({ jobs: [] }) });
    await userEvent.type(await screen.findByLabelText('Hugging Face repository'), '../admin');
    await userEvent.click(screen.getByRole('button', { name: 'Check it' }));
    expect((await screen.findByRole('alert')).textContent).toContain('owner/name');
    expect(calls.some((c) => c.path.includes('/repos/'))).toBe(false);
  });

  it('installs a curated model only after the licence box is ticked, and says when it appears', async () => {
    const state = { jobs: [] as Download[] };
    const { calls } = await renderApp(at, {
      user: admin,
      handler: handler(state, (c) => {
        if (c.path === '/admin/catalog/downloads' && c.method === 'POST') {
          state.jobs = [job({ status: 'queued', bytes_done: 0 })];
          return [202, state.jobs[0]];
        }
        return undefined;
      }),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Install Qwen3 0.6B' }));
    expect((await screen.findByTestId('licence')).textContent).toBe('apache-2.0');
    expect((screen.getByLabelText(/^Name/) as HTMLInputElement).value).toBe('qwen3-0.6b');
    const go = screen.getByRole('button', { name: 'Download and install' }) as HTMLButtonElement;
    expect(go.disabled).toBe(true);
    await userEvent.click(screen.getByRole('checkbox', { name: /accept it/ }));
    await userEvent.click(go);
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST')?.body).toMatchObject({
        repo: repo.repo, revision: repo.sha, files: ['Qwen3-0.6B-Q8_0.gguf'], name: 'qwen3-0.6b', accept_license: true,
        capabilities: ['chat', 'completions'], ctx_size: 8192, load: false,
      }),
    );
    expect((await screen.findByText(/appears on the Models page once its download completes/)).textContent).toContain('qwen3-0.6b');
    expect(screen.getAllByText('Queued').length).toBeGreaterThan(0);
  });

  it('shows the API error next to the form, on the named field', async () => {
    await renderApp(at, { user: admin, handler: handler({ jobs: [] }, (c) => (c.method === 'POST' ? apiError(409, 'already_exists', 'A model has this name.', 'name') : undefined)) });
    await userEvent.click(await screen.findByRole('button', { name: 'Install Qwen3 0.6B' }));
    await userEvent.click(await screen.findByRole('checkbox', { name: /accept it/ }));
    await userEvent.click(screen.getByRole('button', { name: 'Download and install' }));
    expect((await screen.findByRole('alert')).textContent).toBe('A model has this name.');
    expect(screen.getByLabelText(/^Name/).getAttribute('aria-invalid')).toBe('true');
  });

  it('polls only while a job is active and the tab is visible, and cancels', async () => {
    const state = { jobs: [job()] };
    const { calls } = await renderApp(at, {
      user: admin,
      handler: handler(state, (c) => {
        if (c.method === 'DELETE' && c.path === '/admin/catalog/downloads/dl_1') {
          state.jobs = [job({ status: 'cancelled', error: { code: 'cancelled', message: 'Cancelled by an admin.' } })];
          return [200, state.jobs[0]];
        }
        return undefined;
      }),
    });
    const progress = await screen.findByRole('progressbar', { name: /25% downloaded/ });
    expect(progress.getAttribute('value')).toBe('25');
    const polls = () => calls.filter((c) => c.path === '/admin/catalog/downloads' && c.method === 'GET').length;
    await waitFor(() => expect(polls()).toBeGreaterThan(1), { timeout: 4000 });
    await userEvent.click(screen.getByRole('button', { name: 'Cancel download qwen3-0.6b' }));
    expect(await screen.findByText('Cancelled by an admin.')).toBeTruthy();
    const stopped = polls();
    await act(async () => {
      await new Promise((r) => setTimeout(r, 2500));
    });
    expect(polls()).toBe(stopped);
  }, 10_000);

  it('imports from Ollama with the licence named, and reports a missing store', async () => {
    const { calls, unmount } = await renderApp(at, { user: admin, handler: handler({ jobs: [] }, (c) => (c.method === 'POST' ? [202, job({ source: 'ollama', status: 'queued' })] : undefined)) });
    await userEvent.click(await screen.findByRole('button', { name: 'Import qwen3:0.6b' }));
    expect((await screen.findByTestId('licence')).textContent).toBe('Apache License');
    await userEvent.click(screen.getByRole('checkbox', { name: /accept it/ }));
    await userEvent.click(screen.getByRole('button', { name: 'Import' }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST')).toMatchObject({
        path: '/admin/catalog/ollama/import', body: { ollama_name: 'qwen3', tag: '0.6b', name: 'qwen3-0.6b', accept_license: true },
      }),
    );
    unmount();
    await renderApp(at, { user: admin, handler: handler({ jobs: [] }, (c) => (c.path === '/admin/catalog/ollama' ? [200, { object: 'list', dir_found: false, data: [] }] : undefined)) });
    expect((await screen.findByTestId('no-ollama')).textContent).toContain('No Ollama store');
  });
});
