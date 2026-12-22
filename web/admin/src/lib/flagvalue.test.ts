import { describe, expect, it } from 'vitest';
import { parseInput, toInput } from './flagvalue';

describe('flag values', () => {
  it('parses each type', () => {
    expect(parseInput('bool', 'true')).toEqual({ ok: true, value: true });
    expect(parseInput('bool', 'yes').ok).toBe(false);
    expect(parseInput('int', '-5')).toEqual({ ok: true, value: -5 });
    expect(parseInput('int', '1.5').ok).toBe(false);
    expect(parseInput('enum', 'open', ['open', 'closed'])).toEqual({ ok: true, value: 'open' });
    expect(parseInput('enum', 'nope', ['open', 'closed']).ok).toBe(false);
    expect(parseInput('duration', '1h30m')).toEqual({ ok: true, value: '1h30m' });
    expect(parseInput('duration', '10 minutes').ok).toBe(false);
    expect(parseInput('list', 'a\nb, c\n\n')).toEqual({ ok: true, value: ['a', 'b', 'c'] });
    expect(parseInput('json', '{"a":1}')).toEqual({ ok: true, value: { a: 1 } });
    expect(parseInput('json', '{').ok).toBe(false);
    expect(parseInput('string', ' keep spaces ')).toEqual({ ok: true, value: ' keep spaces ' });
  });

  it('round-trips lists', () => {
    expect(toInput('list', ['a', 'b'])).toBe('a\nb');
    expect(toInput('bool', false)).toBe('false');
  });
});
