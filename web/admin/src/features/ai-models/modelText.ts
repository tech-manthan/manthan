// Pure helpers for the Models page: memory in use against the budget, and a model's state in
// words. The memory figures are the server's estimates (`memory_estimate_mb`), not measured use.
import type { AdminModel } from '../../lib/api/types';
import { ago } from '../keys/keyText';

const LOADED = new Set(['ready', 'loading', 'unloading']);

export function isLoaded(m: AdminModel): boolean {
  return LOADED.has(m.runtime.state);
}

export interface MemoryUse {
  segments: { name: string; mb: number }[];
  usedMb: number;
  /** Budget minus the loaded estimates, or null when the budget is not known. */
  freeMb: number | null;
  budgetMb: number | null;
  /** Loaded models without an estimate. */
  unknown: string[];
  /** Whether a model that is not loaded would fit in what is left. */
  fits: (m: AdminModel) => boolean | null;
}

export function memoryUse(models: AdminModel[], budgetMb: number | null): MemoryUse {
  const loaded = models.filter(isLoaded);
  const segments = loaded.map((m) => ({ name: m.name, mb: m.memory_estimate_mb ?? 0 }));
  const usedMb = segments.reduce((a, s) => a + s.mb, 0);
  const freeMb = budgetMb === null ? null : Math.max(0, budgetMb - usedMb);
  return {
    segments,
    usedMb,
    freeMb,
    budgetMb,
    unknown: loaded.filter((m) => m.memory_estimate_mb === null).map((m) => m.name),
    fits: (m) => (freeMb === null || m.memory_estimate_mb === null ? null : m.memory_estimate_mb <= freeMb),
  };
}

export function stateLine(m: AdminModel, now: number): string {
  const r = m.runtime;
  switch (r.state) {
    case 'ready': {
      const what = r.slots_busy > 0 ? 'Answering' : 'Idle';
      return r.loaded_at ? `${what} · loaded ${ago(r.loaded_at, now).toLowerCase()}` : what;
    }
    case 'loading': return 'Loading';
    case 'unloading': return 'Unloading';
    case 'error': return 'Not responding';
    case 'disabled': return 'Turned off';
    default: return 'Not loaded';
  }
}
