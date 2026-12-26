import { afterEach, describe, expect, it } from 'vitest';
import { parseChoice, readChoice, THEME_COOKIE, writeChoice } from './choice';

afterEach(() => {
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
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
});
