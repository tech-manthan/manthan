// Turns the text an admin types into a flag value of the flag's type, and back.
import type { FlagType, Json } from './api/types';

export type Parsed = { ok: true; value: Json } | { ok: false; error: string };

const DURATION = /^(\d+(ms|s|m|h|d))+$/;

/** Text shown in an edit field for a value. */
export function toInput(type: FlagType, v: Json): string {
  if (type === 'list' && Array.isArray(v)) return v.join('\n');
  if (type === 'json') return JSON.stringify(v, null, 2);
  if (v === null || v === undefined) return '';
  return String(v);
}

/** Parses the edit field for a flag type; `allowed` restricts enum values. */
export function parseInput(type: FlagType, text: string, allowed?: string[]): Parsed {
  const t = text.trim();
  switch (type) {
    case 'bool':
      if (t === 'true' || t === 'false') return { ok: true, value: t === 'true' };
      return { ok: false, error: 'Choose true or false.' };
    case 'int':
      if (/^-?\d+$/.test(t) && Number.isSafeInteger(Number(t))) return { ok: true, value: Number(t) };
      return { ok: false, error: 'Enter a whole number.' };
    case 'enum':
      if (allowed && !allowed.includes(t)) return { ok: false, error: `Choose one of: ${allowed.join(', ')}.` };
      return { ok: true, value: t };
    case 'duration':
      if (DURATION.test(t)) return { ok: true, value: t };
      return { ok: false, error: 'Enter a duration such as 15m, 1h30m or 7d.' };
    case 'string':
      return { ok: true, value: text };
    case 'list':
      return {
        ok: true,
        value: text
          .split(/[\n,]/)
          .map((s) => s.trim())
          .filter(Boolean),
      };
    case 'json':
      try {
        return { ok: true, value: JSON.parse(text) as Json };
      } catch {
        return { ok: false, error: 'Enter valid JSON.' };
      }
  }
}
