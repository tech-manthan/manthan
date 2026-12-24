import { describe, expect, it } from 'vitest';
import { changed, flagCategory, matchesFlag, sourceLabel, typeLabel, valueText } from './flagText';
import type { FlagView } from '../../lib/api/types';

const f = (over: Partial<FlagView> = {}): FlagView => ({
  key: 'auth.signup.mode', type: 'enum', allowed: ['open', 'closed'], default: 'closed', value: 'closed', source: 'default',
  override: null, scopes: ['global'], client_visible: true, restart_required: false, pending_restart: false, description: 'Who can join.', ...over,
});

describe('flag text', () => {
  it('names where a value comes from in words', () => {
    expect(sourceLabel('default')).toBe('Default');
    expect(sourceLabel('file')).toBe('Config file');
    expect(sourceLabel('env')).toBe('Environment');
    expect(sourceLabel('override')).toBe('Set here');
    expect(sourceLabel('rule')).toBe('A rule');
  });

  it('names types in words', () => {
    expect(typeLabel('bool')).toBe('On or off');
    expect(typeLabel('enum')).toBe('Choice');
    expect(typeLabel('int')).toBe('Number');
  });

  it('shows values as text', () => {
    expect(valueText('bool', true)).toBe('On');
    expect(valueText('bool', false)).toBe('Off');
    expect(valueText('list', ['a', 'b'])).toBe('a, b');
    expect(valueText('list', [])).toBe('(empty)');
    expect(valueText('string', '')).toBe('(empty)');
    expect(valueText('json', { a: 1 })).toBe('{"a":1}');
  });

  it('filters by text, type and changed', () => {
    expect(matchesFlag(f(), { q: 'JOIN', type: '', changedOnly: false })).toBe(true);
    expect(matchesFlag(f(), { q: 'signup', type: 'bool', changedOnly: false })).toBe(false);
    expect(matchesFlag(f(), { q: '', type: '', changedOnly: true })).toBe(false);
    expect(changed(f({ source: 'file' }))).toBe(true);
    expect(matchesFlag(f({ source: 'override' }), { q: '', type: 'enum', changedOnly: true })).toBe(true);
  });

  it('groups by the first segment of the key', () => {
    expect(flagCategory('auth.signup.mode')).toBe('auth');
    expect(flagCategory('x')).toBe('x');
  });
});
