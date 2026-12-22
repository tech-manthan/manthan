// Display helpers. All output is plain text; Svelte escapes it.

/** Unix seconds → local date and time, or a dash. */
export function when(ts: number | null | undefined): string {
  if (ts === null || ts === undefined || ts <= 0) return '—';
  return new Date(ts * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

export function num(n: number | null | undefined): string {
  return n === null || n === undefined ? '—' : n.toLocaleString();
}

export function duration(seconds: number): string {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d) return `${d}d ${h}h`;
  if (h) return `${h}h ${m}m`;
  return `${m}m ${Math.floor(seconds % 60)}s`;
}

/** Any JSON value as compact text. */
export function json(v: unknown): string {
  if (typeof v === 'string') return JSON.stringify(v);
  try {
    return JSON.stringify(v) ?? 'null';
  } catch {
    return String(v);
  }
}

/** Error to a message safe to show (API messages are written for end users, ADR-0012). */
export function errorText(e: unknown): string {
  if (e instanceof Error) return e.message;
  return 'Something went wrong.';
}

/** `yyyy-mm-dd` (local) → Unix seconds at local midnight, or undefined. */
export function dateToUnix(d: string, endOfDay = false): number | undefined {
  if (!d) return undefined;
  const t = new Date(`${d}T${endOfDay ? '23:59:59' : '00:00:00'}`).getTime();
  return Number.isFinite(t) ? Math.floor(t / 1000) : undefined;
}
