// Plain words for feature flags: where a value comes from, what type it is, the value as text,
// and the list filter. Pure, no requests.
import type { FlagLayer, FlagType, FlagView, Json } from '../../lib/api/types';

export function sourceLabel(s: FlagLayer | string): string {
  switch (s) {
    case 'default': return 'Default';
    case 'file': return 'Config file';
    case 'env': return 'Environment';
    case 'override': return 'Set here';
    case 'rule': return 'A rule';
    default: return s;
  }
}

export function typeLabel(t: FlagType | string): string {
  switch (t) {
    case 'bool': return 'On or off';
    case 'enum': return 'Choice';
    case 'int': return 'Number';
    case 'duration': return 'Duration';
    case 'string': return 'Text';
    case 'list': return 'List';
    case 'json': return 'JSON';
    default: return t;
  }
}

export function valueText(type: FlagType | string, v: Json): string {
  if (type === 'bool' && typeof v === 'boolean') return v ? 'On' : 'Off';
  if (Array.isArray(v)) return v.length ? v.map((x) => (typeof x === 'string' ? x : JSON.stringify(x))).join(', ') : '(empty)';
  if (v === '' ) return '(empty)';
  if (typeof v === 'string') return v;
  return JSON.stringify(v) ?? 'null';
}

/** Set somewhere other than the built-in default. */
export function changed(f: Pick<FlagView, 'source'>): boolean {
  return f.source !== 'default';
}

export interface FlagFilter {
  q: string;
  type: FlagType | '';
  changedOnly: boolean;
}

export function matchesFlag(f: FlagView, filter: FlagFilter): boolean {
  if (filter.type && f.type !== filter.type) return false;
  if (filter.changedOnly && !changed(f)) return false;
  const q = filter.q.trim().toLowerCase();
  if (!q) return true;
  return f.key.toLowerCase().includes(q) || f.description.toLowerCase().includes(q);
}

export function flagCategory(key: string): string {
  return key.split('.')[0] ?? key;
}
