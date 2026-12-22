// Date-range helpers for the usage page (`from`/`to` are Unix seconds; at most 366 days).
import { dateToUnix } from './format';

/** `yyyy-mm-dd` for a Date, local time. */
export function isoDay(d: Date): string {
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** The last `days` days up to today, as date-input values. */
export function lastDays(days: number, now: Date = new Date()): { from: string; to: string } {
  const start = new Date(now);
  start.setDate(start.getDate() - (days - 1));
  return { from: isoDay(start), to: isoDay(now) };
}

export const MAX_RANGE_DAYS = 366;

/** Turns date inputs into a query range, or an error message. */
export function rangeOf(from: string, to: string): { from: number; to: number } | string {
  const f = dateToUnix(from);
  const t = dateToUnix(to, true);
  if (f === undefined || t === undefined) return 'Choose both dates.';
  if (f > t) return 'The start date is after the end date.';
  if (t - f > MAX_RANGE_DAYS * 86400) return `The range can be at most ${MAX_RANGE_DAYS} days.`;
  return { from: f, to: t };
}
