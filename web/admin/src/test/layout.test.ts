// Phone layout guards. On a phone, anything wider than the screen makes Chrome zoom the whole
// page out. The usual escape is an absolutely positioned element (a visually hidden label) inside
// a sideways scroller that is not its containing block: the overflow does not clip it, so it
// widens the page. These checks keep the CSS rules that prevent that. The full check at 390 px
// with a real browser is described in the README (Phone layout).
/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

// Read from disk: Vitest replaces CSS imports (even `?raw`) with empty modules.
const SRC = join(dirname(fileURLToPath(import.meta.url)), '..');
const indexCss = readFileSync(join(SRC, 'index.css'), 'utf8');
const frontCss = readFileSync(join(SRC, 'features/front/front.css'), 'utf8');

interface Rule {
  selector: string;
  body: string;
}

/** Innermost `selector { body }` blocks, including those inside `@media`. */
function rules(css: string): Rule[] {
  const clean = css.replace(/\/\*[\s\S]*?\*\//g, '');
  return [...clean.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => ({ selector: (m[1] ?? '').trim(), body: m[2] ?? '' }));
}

function decl(body: string, prop: string): string | undefined {
  const m = new RegExp(`(?:^|;|\\s)${prop}\\s*:\\s*([^;]+)`).exec(body);
  return m?.[1]?.trim();
}

function rule(css: string, selector: string): Rule {
  const r = rules(css).find((x) => x.selector === selector);
  if (!r) throw new Error(`no rule for ${selector}`);
  return r;
}

const ALL = [...rules(indexCss), ...rules(frontCss)];

describe('phone layout CSS', () => {
  it('every sideways scroller is the containing block of its positioned children', () => {
    const scrollers = ALL.filter((r) => /^(auto|scroll)\b/.test(decl(r.body, 'overflow-x') ?? decl(r.body, 'overflow') ?? ''));
    expect(scrollers.length).toBeGreaterThan(0);
    const loose = scrollers.filter((r) => !/^(relative|absolute|fixed|sticky)$/.test(decl(r.body, 'position') ?? '')).map((r) => r.selector);
    expect(loose).toEqual([]);
  });

  it('the table wrapper scrolls, fits its parent and can shrink', () => {
    const { body } = rule(indexCss, '.table-scroll');
    expect(decl(body, 'overflow-x')).toBe('auto');
    expect(decl(body, 'position')).toBe('relative');
    expect(decl(body, 'max-width')).toBe('100%');
    expect(decl(body, 'min-width')).toBe('0');
  });

  it('visually hidden text is pinned and clipped to nothing', () => {
    const { body } = rule(indexCss, '.sr-only');
    expect(decl(body, 'position')).toBe('absolute');
    expect(decl(body, 'top')).toBe('0');
    expect(decl(body, 'left')).toBe('0');
    expect(decl(body, 'clip-path')).toBe('inset(50%)');
  });

  it('dialogs never exceed the screen and break long tokens', () => {
    const { body } = rule(indexCss, 'dialog.dlg');
    expect(decl(body, 'max-width')).toBe('calc(100vw - 32px)');
    expect(decl(body, 'overflow-wrap')).toBe('anywhere');
  });

  it('code (keys, URLs) breaks anywhere', () => {
    expect(decl(rule(indexCss, 'code').body, 'overflow-wrap')).toBe('anywhere');
  });
});
