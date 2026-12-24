// Pure helpers for the Usage page: the period switch, totals, the day chart and CSV export.
import type { UsageBucket } from '../../lib/api/types';

export type Period = 'today' | '7d' | '14d' | '30d';

export const PERIODS: { id: Period; label: string; days: number }[] = [
  { id: 'today', label: 'Today', days: 1 },
  { id: '7d', label: '7 days', days: 7 },
  { id: '14d', label: '14 days', days: 14 },
  { id: '30d', label: '30 days', days: 30 },
];

/** From local midnight `days - 1` days ago until now, as Unix seconds. */
export function periodRange(p: Period, now: Date = new Date()): { from: number; to: number } {
  const days = PERIODS.find((x) => x.id === p)?.days ?? 7;
  const start = new Date(now);
  start.setHours(0, 0, 0, 0);
  start.setDate(start.getDate() - (days - 1));
  return { from: Math.floor(start.getTime() / 1000), to: Math.floor(now.getTime() / 1000) };
}

export function totals(rows: UsageBucket[]): { requests: number; tokens: number; errors: number } {
  return rows.reduce(
    (a, r) => ({ requests: a.requests + r.requests, tokens: a.tokens + r.prompt_tokens + r.completion_tokens, errors: a.errors + r.errors }),
    { requests: 0, tokens: 0, errors: 0 },
  );
}

export function median(xs: number[]): number | null {
  if (xs.length === 0) return null;
  const s = [...xs].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m]! : (s[m - 1]! + s[m]!) / 2;
}

/**
 * One bar per day from `from` to `to`, zero where the server has no bucket. Day buckets are UTC
 * days (`yyyy-mm-dd`), like the daily token limits (db-schema.md § usage_events).
 */
export function dayBars(rows: UsageBucket[], from: number, to: number): { day: string; tokens: number; requests: number }[] {
  const by = new Map(rows.map((r) => [r.bucket, r]));
  const out: { day: string; tokens: number; requests: number }[] = [];
  for (let t = Math.floor(from / 86400) * 86400, i = 0; t <= to && i < 400; t += 86400, i += 1) {
    const day = new Date(t * 1000).toISOString().slice(0, 10);
    const r = by.get(day);
    out.push({ day, tokens: r ? r.prompt_tokens + r.completion_tokens : 0, requests: r?.requests ?? 0 });
  }
  return out;
}

/** CSV (RFC 4180). Cells that a spreadsheet would run as a formula get a leading quote. */
export function toCsv<T extends Record<string, unknown>>(rows: T[], columns: (keyof T & string)[]): string {
  const cell = (v: unknown): string => {
    let s = v === null || v === undefined ? '' : String(v);
    if (/^[=+\-@\t\r]/.test(s) && typeof v === 'string') s = `'${s}`;
    return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
  };
  return [columns.join(','), ...rows.map((r) => columns.map((c) => cell(r[c])).join(','))].map((l) => `${l}\r\n`).join('');
}

/** Offers `text` as a file download (a same-origin blob: URL, revoked straight after). */
export function downloadText(name: string, text: string, type = 'text/csv'): void {
  if (typeof URL.createObjectURL !== 'function') return;
  const url = URL.createObjectURL(new Blob([text], { type }));
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}
