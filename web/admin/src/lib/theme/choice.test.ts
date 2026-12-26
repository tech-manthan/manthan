import { afterEach, describe, expect, it } from 'vitest';
import { CHAT_THEME_COOKIE, parseChoice, readChoice, THEME_COOKIE, withChoice, writeChoice } from './choice';
import { resolveMode } from './apply';
import { parseTheme } from './theme';

const effectiveMode = (choice: Parameters<typeof withChoice>[1], server: 'light' | 'dark' | 'system', dark: boolean) =>
  resolveMode(withChoice(parseTheme({ mode: server }), choice).mode, dark);

afterEach(() => {
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
  document.cookie = `${CHAT_THEME_COOKIE}=; Path=/; Max-Age=0`;
});

describe('theme choice', () => {
  it('is null until the person chooses, then survives a reload through its cookie', () => {
    expect(readChoice()).toBeNull();
    writeChoice('dark');
    expect(readChoice()).toBe('dark');
    writeChoice('system');
    expect(readChoice()).toBe('system');
  });

  it('writes a year-long, site-wide, SameSite=Lax cookie, Secure on https only', () => {
    const doc = { cookie: '' } as Document;
    const set: string[] = [];
    Object.defineProperty(doc, 'cookie', { set: (v: string) => set.push(v), get: () => '' });
    writeChoice('light', '', doc, { protocol: 'https:' } as Location);
    writeChoice('dark', '/chat', doc, { protocol: 'http:' } as Location);
    expect(set[0]).toBe(`${THEME_COOKIE}=light; Path=/; Max-Age=31536000; SameSite=Lax; Secure`);
    expect(set[1]).toBe(`${THEME_COOKIE}=dark; Path=/; Max-Age=31536000; SameSite=Lax`);
    // The chat's own copy is dropped, so the chat follows the shared choice.
    expect(set[2]).toBe(`${CHAT_THEME_COOKIE}=; Path=/chat; Max-Age=0; SameSite=Lax`);
    expect(set).toHaveLength(3);
  });

  it('ignores anything that is not a choice', () => {
    document.cookie = `${THEME_COOKIE}=purple; Path=/`;
    expect(readChoice()).toBeNull();
    const doc = { cookie: `a=b; ${THEME_COOKIE}="><x; other=dark` } as Document;
    expect(readChoice(doc)).toBeNull();
    expect(readChoice({ cookie: `x=1;  ${THEME_COOKIE}=light ` } as Document)).toBe('light');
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
});
