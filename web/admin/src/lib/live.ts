// Helpers for the dashboard's live model panel: a short in-memory history of busy slots per
// model, drawn as a strip chart. Nothing is stored outside this tab's memory.
import type { AdminModel, ModelState } from './api/types';

/** Samples kept per model (at one sample per poll of 5 s: three minutes). */
export const TRACE_SAMPLES = 36;

/** Appends the busy fraction of each model to its history, keeping at most `max` samples. */
export function record(history: Map<string, number[]>, models: AdminModel[], max = TRACE_SAMPLES): Map<string, number[]> {
  const next = new Map<string, number[]>();
  for (const m of models) {
    const total = m.runtime.slots_total;
    const frac = total > 0 ? Math.min(1, m.runtime.slots_busy / total) : 0;
    next.set(m.id, [...(history.get(m.id) ?? []), frac].slice(-max));
  }
  return next;
}

/**
 * SVG path data for a strip chart in a 100 × 40 box: `line` through the samples and `area`
 * closed to the baseline. Samples are right-aligned, so the newest is always at the right edge.
 */
export function tracePaths(samples: number[], max = TRACE_SAMPLES): { line: string; area: string } {
  if (samples.length === 0) return { line: '', area: '' };
  const step = 100 / (max - 1);
  const x0 = 100 - (samples.length - 1) * step;
  const pts = samples.map((v, i) => `${(x0 + i * step).toFixed(2)},${(38 - Math.max(0, Math.min(1, v)) * 34).toFixed(2)}`);
  if (pts.length === 1) pts.unshift(`${(x0 - step).toFixed(2)},${pts[0]!.split(',')[1]}`);
  const first = pts[0]!.split(',')[0];
  const line = `M${pts.join('L')}`;
  return { line, area: `${line}L100,38L${first},38Z` };
}

const ORDER: Record<ModelState, number> = { ready: 0, loading: 1, unloading: 2, error: 3, unloaded: 4, disabled: 5 };

/** Models in panel order: working ones first, then by name. */
export function panelOrder(models: AdminModel[]): AdminModel[] {
  return [...models].sort((a, b) => {
    const s = (ORDER[a.runtime.state] ?? 9) - (ORDER[b.runtime.state] ?? 9);
    return s || a.name.localeCompare(b.name);
  });
}

/** Plain words for a model state, used as badge text. */
export function stateLabel(s: ModelState | string): string {
  switch (s) {
    case 'ready': return 'Ready';
    case 'loading': return 'Loading';
    case 'unloading': return 'Unloading';
    case 'error': return 'Error';
    case 'unloaded': return 'Unloaded';
    case 'disabled': return 'Disabled';
    default: return s;
  }
}

/** Local midnight today, as Unix seconds. */
export function startOfToday(now: Date = new Date()): number {
  const d = new Date(now);
  d.setHours(0, 0, 0, 0);
  return Math.floor(d.getTime() / 1000);
}
