import { describe, expect, it } from 'vitest';
import { inline, parse, safeHref } from './markdown';

describe('markdown', () => {
  it('parses blocks', () => {
    const b = parse('# Title\n\nSome **bold** text.\n\n- a\n- b\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |');
    expect(b.map((x) => x.t)).toEqual(['h', 'p', 'ul', 'code', 'table']);
    const code = b[3];
    expect(code?.t === 'code' && code.lang).toBe('rust');
    expect(code?.t === 'code' && code.v).toBe('fn main() {}');
  });

  it('keeps an unfinished code block open while streaming', () => {
    const b = parse('```py\nprint(1)');
    expect(b[0]).toMatchObject({ t: 'code', open: true, v: 'print(1)' });
  });

  it('allows only web and mail links', () => {
    expect(safeHref('javascript' + ':alert(1)')).toBeNull();
    expect(safeHref('data:text/html,x')).toBeNull();
    expect(safeHref('mailto:a@b.example')).toBe('mailto:a@b.example');
    const spans = inline('[x](javascript' + ':alert(1))');
    expect(spans.some((s) => s.t === 'link')).toBe(false);
  });

  it('treats HTML as text', () => {
    const b = parse('<img src=x onerror=alert(1)>');
    expect(b[0]).toEqual({ t: 'p', c: [{ t: 'text', v: '<img src=x onerror=alert(1)>' }] });
  });
});
