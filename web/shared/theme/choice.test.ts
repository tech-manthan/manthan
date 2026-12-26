import { afterEach, describe, expect, it } from 'vitest';
import { markSavedChoice, moveOldChatChoice, OLD_CHAT_THEME_COOKIE, parseChoice, readChoice, THEME_COOKIE, withChoice, writeChoice } from './choice';
import { resolveMode } from './apply';
import { parseTheme } from './theme';

const effectiveMode = (choice: Parameters<typeof withChoice>[1], server: 'light' | 'dark' | 'system', dark: boolean) =>
  resolveMode(withChoice(parseTheme({ mode: server }), choice).mode, dark);

/** A cookie jar that records every write, as `document.cookie` would receive it. */
function jar(initial: string, protocol = 'https:') {
  const set: string[] = [];
  let cookie = initial;
  const doc = {} as Document;
  Object.defineProperty(doc, 'cookie', {
    get: () => cookie,
    set: (v: string) => {
      set.push(v);
      const [pair] = v.split(';');
      const name = pair!.slice(0, pair!.indexOf('='));
      const kept = cookie.split(';').map((p) => p.trim()).filter((p) => p && !p.startsWith(`${name}=`));
      if (!/Max-Age=0/.test(v)) kept.push(pair!);
      cookie = kept.join('; ');
    },
  });
  return { doc, set, loc: { protocol } as Location };
}

afterEach(() => {
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
  document.cookie = `${OLD_CHAT_THEME_COOKIE}=; Path=/; Max-Age=0`;
  delete document.documentElement.dataset.theme;
});

describe('theme choice', () => {
  it('is null until the person chooses, then survives a reload through its cookie', () => {
    expect(readChoice()).toBeNull();
    writeChoice('dark');
    expect(readChoice()).toBe('dark');
    writeChoice('system');
    expect(readChoice()).toBe('system');
  });

  it('writes one year-long, site-wide, SameSite=Lax cookie, Secure on https only', () => {
    const a = jar('');
    writeChoice('light', a.doc, a.loc);
    const b = jar('', 'http:');
    writeChoice('dark', b.doc, b.loc);
    expect(a.set).toEqual([`${THEME_COOKIE}=light; Path=/; Max-Age=31536000; SameSite=Lax; Secure`]);
    expect(b.set).toEqual([`${THEME_COOKIE}=dark; Path=/; Max-Age=31536000; SameSite=Lax`]);
  });

  it('reads only the one cookie, and ignores anything that is not a choice', () => {
    document.cookie = `${THEME_COOKIE}=purple; Path=/`;
    expect(readChoice()).toBeNull();
    expect(readChoice({ cookie: `a=b; ${THEME_COOKIE}="><x; other=dark` } as Document)).toBeNull();
    expect(readChoice({ cookie: `x=1;  ${THEME_COOKIE}=light ` } as Document)).toBe('light');
    expect(readChoice({ cookie: `${OLD_CHAT_THEME_COOKIE}=dark` } as Document)).toBeNull();
    expect(parseChoice('dark')).toBe('dark');
    expect(parseChoice('Dark')).toBeNull();
    expect(parseChoice(5)).toBeNull();
  });

  it('resolves the mode: the choice over the server, system follows the device', () => {
    expect(effectiveMode(null, 'dark', false)).toBe('dark');
    expect(effectiveMode(null, 'system', true)).toBe('dark');
    expect(effectiveMode('light', 'dark', true)).toBe('light');
    expect(effectiveMode('dark', 'light', false)).toBe('dark');
    expect(effectiveMode('system', 'dark', false)).toBe('light');
    expect(effectiveMode('system', 'light', true)).toBe('dark');
    // The admin's palette and accent stay whatever the person picks.
    const custom = parseTheme({ accent: '#2E7DFF', dark: { bg: '#000000' } });
    const t = withChoice(custom, 'dark');
    expect(t.accent).toBe('#2E7DFF');
    expect(t.dark.bg).toBe('#000000');
    expect(withChoice(custom, null)).toBe(custom);
  });

  it('puts a saved light or dark choice on the page before the first render', () => {
    markSavedChoice({ cookie: `${THEME_COOKIE}=system`, documentElement: document.documentElement } as Document);
    expect(document.documentElement.dataset.theme).toBeUndefined();
    writeChoice('dark');
    markSavedChoice();
    expect(document.documentElement.dataset.theme).toBe('dark');
  });
});

describe("the web chat's old cookie", () => {
  it('moves into the shared cookie once and is deleted, so the choice is kept', () => {
    const j = jar(`a=b; ${OLD_CHAT_THEME_COOKIE}=dark`);
    expect(moveOldChatChoice('/chat', j.doc, j.loc)).toBe('dark');
    expect(j.set).toEqual([
      `${THEME_COOKIE}=dark; Path=/; Max-Age=31536000; SameSite=Lax; Secure`,
      `${OLD_CHAT_THEME_COOKIE}=; Path=/chat; Max-Age=0; SameSite=Lax; Secure`,
      `${OLD_CHAT_THEME_COOKIE}=; Path=/; Max-Age=0; SameSite=Lax; Secure`,
    ]);
    expect(readChoice(j.doc)).toBe('dark');
    expect(j.doc.cookie).not.toContain(OLD_CHAT_THEME_COOKIE);
    // A second start finds nothing to move and writes nothing.
    j.set.length = 0;
    expect(moveOldChatChoice('/chat', j.doc, j.loc)).toBe('dark');
    expect(j.set).toEqual([]);
  });

  it('gives way to the shared cookie, the newer single choice, and is still deleted', () => {
    const j = jar(`${THEME_COOKIE}=light; ${OLD_CHAT_THEME_COOKIE}=dark`);
    expect(moveOldChatChoice('/chat', j.doc, j.loc)).toBe('light');
    expect(readChoice(j.doc)).toBe('light');
    expect(j.doc.cookie).not.toContain(OLD_CHAT_THEME_COOKIE);
  });

  it('is deleted without a trace when it holds no choice, and at / for a chat at the root', () => {
    const j = jar(`${OLD_CHAT_THEME_COOKIE}=purple`, 'http:');
    expect(moveOldChatChoice('', j.doc, j.loc)).toBeNull();
    expect(j.set).toEqual([`${OLD_CHAT_THEME_COOKIE}=; Path=/; Max-Age=0; SameSite=Lax`]);
    expect(readChoice(j.doc)).toBeNull();
  });

  it('works on the real cookie jar', () => {
    document.cookie = `${OLD_CHAT_THEME_COOKIE}=system; Path=/`;
    expect(moveOldChatChoice('/chat')).toBe('system');
    expect(readChoice()).toBe('system');
    // Deleted: no value is left under the old name.
    expect(document.cookie).not.toMatch(new RegExp(`${OLD_CHAT_THEME_COOKIE}=[a-z]`));
  });
});
