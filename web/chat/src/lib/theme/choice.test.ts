import { afterEach, describe, expect, it } from 'vitest';
import { parseChoice, readChoice, SHARED_THEME_COOKIE, THEME_COOKIE, writeChoice } from './choice';

afterEach(() => {
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
  document.cookie = `${SHARED_THEME_COOKIE}=; Path=/; Max-Age=0`;
});

describe('theme choice', () => {
  it('survives a reload through its cookie', () => {
    expect(readChoice()).toBeNull();
    writeChoice('dark');
    // A reload reads the same cookie jar.
    expect(readChoice()).toBe('dark');
    writeChoice('system');
    expect(readChoice()).toBe('system');
  });
  it('ignores anything that is not a choice', () => {
    document.cookie = `${THEME_COOKIE}=purple; Path=/`;
    expect(readChoice()).toBeNull();
    expect(parseChoice('light')).toBe('light');
    expect(parseChoice(5)).toBeNull();
  });
  it('follows the shared choice of the front page and console when the chat has none', () => {
    document.cookie = `${SHARED_THEME_COOKIE}=dark; Path=/`;
    expect(readChoice()).toBe('dark');
    // A chat choice of its own wins, system included.
    document.cookie = `${THEME_COOKIE}=system; Path=/`;
    expect(readChoice()).toBe('system');
    // A bad chat value falls back to the shared one.
    document.cookie = `${THEME_COOKIE}=purple; Path=/`;
    expect(readChoice()).toBe('dark');
  });
  it('writes the shared cookie too, site-wide, so one choice covers every page', () => {
    const set: string[] = [];
    const doc = {} as Document;
    Object.defineProperty(doc, 'cookie', { set: (v: string) => set.push(v), get: () => '' });
    writeChoice('light', doc, { protocol: 'https:' } as Location);
    expect(set).toHaveLength(2);
    expect(set[0]).toMatch(new RegExp(`^${THEME_COOKIE}=light; Path=[^;]+; Max-Age=31536000; SameSite=Lax; Secure$`));
    expect(set[1]).toBe(`${SHARED_THEME_COOKIE}=light; Path=/; Max-Age=31536000; SameSite=Lax; Secure`);
  });
});
