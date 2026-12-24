import { describe, expect, it } from 'vitest';
import type { AdminModel } from '../../lib/api/types';
import { auditLabel, compact, failedShare, headline, isPublicOrigin, modelKind, runningFor, setupSteps } from './summary';

function model(name: string, state: AdminModel['runtime']['state'], caps = ['chat']): AdminModel {
  return {
    id: name, object: 'model', name, display_name: name, source: 'config', backend: 'llama_server', capabilities: caps,
    path: null, mmproj_path: null, url: null, ctx_size: 8192, parallel: 2, max_output_tokens: 2048, memory_estimate_mb: null,
    aliases: [], owned_by: 'manthan',
    effective: { enabled: true, allowed_plans: [], load_mode: 'on_demand', idle_unload: '10m', max_context: 8192 },
    runtime: { state, slots_total: 2, slots_busy: 0, queue_depth: 0, loaded_at: null, last_error: null },
    created_at: 1, updated_at: 1,
  };
}

describe('headline', () => {
  it.each([
    [[], 'No models yet. Add one to get started.'],
    [[model('a', 'unloaded')], 'No model is loaded yet. Models load on the first request.'],
    [[model('a', 'loading')], 'A model is loading.'],
    [[model('a', 'error')], 'No model is answering right now.'],
    [[model('a', 'ready')], 'One model is loaded and answering.'],
    [[model('a', 'ready'), model('b', 'ready'), model('c', 'unloaded')], 'Two models are loaded and answering.'],
    [Array.from({ length: 12 }, (_, i) => model(`m${i}`, 'ready')), '12 models are loaded and answering.'],
  ])('%#', (models, text) => {
    expect(headline(models as AdminModel[])).toBe(text);
  });
});

describe('numbers', () => {
  it.each([
    [0, '0'],
    [999, '999'],
    [1284, '1,284'],
    [15_300, '15.3k'],
    [2_410_000, '2.41M'],
    [3_000_000_000, '3B'],
  ])('compact(%i) = %s', (n, s) => {
    expect(compact(n)).toBe(s);
  });

  it('works out the failed share of today’s requests', () => {
    expect(failedShare([])).toBe('0%');
    expect(failedShare([{ requests: 1000, errors: 2 }, { requests: 0, errors: 0 }])).toBe('0.2%');
    expect(failedShare([{ requests: 3, errors: 1 }])).toBe('33%');
  });

  it('says how long the server has run', () => {
    expect(runningFor(3 * 86400 + 4 * 3600 + 12)).toBe('running for 3 days, 4 hours');
    expect(runningFor(3600 + 120)).toBe('running for 1 hour, 2 minutes');
    expect(runningFor(42)).toBe('running for less than a minute');
  });

  it('names the kind of model', () => {
    expect(modelKind(['chat', 'tools'])).toBe('Chat');
    expect(modelKind(['embeddings'])).toBe('Embeddings');
    expect(modelKind(['completions'])).toBe('Completions');
  });
});

describe('setup checklist', () => {
  it('counts done steps and keeps unknown ones open', () => {
    const steps = setupSteps({ modelLoaded: true, online: true, invited: false, email: null, themed: false });
    expect(steps.map((s) => s.id)).toEqual(['model', 'online', 'invite', 'email', 'theme']);
    expect(steps.filter((s) => s.done).length).toBe(2);
    expect(steps.find((s) => s.id === 'email')?.done).toBe(false);
  });

  it('treats only https on a non-local host as online', () => {
    expect(isPublicOrigin('https:', 'box.tail1234.ts.net')).toBe(true);
    for (const [p, h] of [['http:', 'box.example'], ['https:', 'localhost'], ['https:', '127.0.0.1'], ['https:', '[::1]'], ['https:', 'mac.local']])
      expect(isPublicOrigin(p!, h!)).toBe(false);
  });
});

describe('audit labels', () => {
  it('turns actions into plain words', () => {
    expect(auditLabel('user.email_verified', 'success')).toBe('Verified their email address');
    expect(auditLabel('invite.redeem', 'success')).toBe('Joined with an invite');
    expect(auditLabel('auth.login.failure', 'failure')).toBe('Failed to sign in');
    expect(auditLabel('model.load', 'success')).toBe('Loaded a model');
    expect(auditLabel('something.new', 'success')).toBe('something.new');
    expect(auditLabel('model.load', 'failure')).toBe('Loaded a model (failed)');
  });
});
