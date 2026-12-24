import { describe, expect, it } from 'vitest';
import { model } from '../../test/fixtures';
import { memoryUse, stateLine } from './modelText';

describe('memoryUse', () => {
  it('adds up the estimates of loaded models against the budget', () => {
    const a = model('a', { state: 'ready' });
    a.memory_estimate_mb = 4096;
    const b = model('b', { state: 'unloaded' });
    b.memory_estimate_mb = 2048;
    const c = model('c', { state: 'loading' });
    const m = memoryUse([a, b, c], 9216);
    expect(m.segments.map((s) => s.name)).toEqual(['a', 'c']);
    expect(m.usedMb).toBe(4096);
    expect(m.freeMb).toBe(5120);
    expect(m.unknown).toEqual(['c']);
    expect(m.fits(b)).toBe(true);
  });

  it('has no free figure without a budget and never goes below zero', () => {
    const a = model('a');
    a.memory_estimate_mb = 10_000;
    expect(memoryUse([a], null).freeMb).toBeNull();
    expect(memoryUse([a], 9216).freeMb).toBe(0);
  });
});

describe('stateLine', () => {
  const now = 10 * 86400;
  it('says what the model is doing in words', () => {
    expect(stateLine(model('a', { state: 'ready', slots_busy: 1, loaded_at: now - 3 * 86400 }), now)).toBe('Answering · loaded 3 days ago');
    expect(stateLine(model('a', { state: 'ready', slots_busy: 0, loaded_at: now - 60 }), now)).toBe('Idle · loaded 1 minute ago');
    expect(stateLine(model('a', { state: 'unloaded', loaded_at: null }), now)).toBe('Not loaded');
    expect(stateLine(model('a', { state: 'error', last_error: 'boom' }), now)).toBe('Not responding');
    expect(stateLine(model('a', { state: 'loading' }), now)).toBe('Loading');
  });
});
