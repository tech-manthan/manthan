import { afterEach, describe, expect, it } from 'vitest';
import { accentInk, contrast, parseHex } from './color';
import { DEFAULT_THEME, parseTheme, safeAssetUrl } from './theme';
import { applyTheme, resolveMode } from './apply';

describe('colour maths', () => {
  it('parses 3- and 6-digit hex, and refuses anything else', () => {
    expect(parseHex('#fff')).toEqual([255, 255, 255]);
    expect(parseHex('#17181A')).toEqual([23, 24, 26]);
    for (const bad of ['red', '#12', '#1234567', 'url(x)', '#ggg', '', 'var(--x)']) expect(parseHex(bad)).toBeNull();
  });

  it('computes WCAG contrast ratios', () => {
    expect(contrast('#000000', '#ffffff')).toBeCloseTo(21, 0);
    expect(contrast('#ffffff', '#ffffff')).toBeCloseTo(1, 5);
    // The approved ink on the approved ground is well above AA.
    expect(contrast('#17181A', '#F1F1EF')).toBeGreaterThan(12);
  });

  it('darkens the accent until white text on it reaches 4.5:1', () => {
    const ink = accentInk('#FF5B1F');
    expect(contrast(ink, '#ffffff')).toBeGreaterThanOrEqual(4.5);
    // Close to the hand-picked #C2410C from the brand rules, not black.
    expect(contrast(ink, '#ffffff')).toBeLessThan(6);
    // An accent that is already dark enough is kept.
    expect(accentInk('#1D4ED8')).toBe('#1D4ED8');
  });
});

describe('parseTheme', () => {
  it('returns the Instrument default for nothing or junk', () => {
    expect(parseTheme(undefined)).toEqual(DEFAULT_THEME);
    expect(parseTheme('x')).toEqual(DEFAULT_THEME);
    expect(parseTheme([1, 2])).toEqual(DEFAULT_THEME);
    expect(DEFAULT_THEME.accent).toBe('#FF5B1F');
    expect(DEFAULT_THEME.light.bg).toBe('#F1F1EF');
    expect(DEFAULT_THEME.light.fg).toBe('#17181A');
    expect(DEFAULT_THEME.light.muted).toBe('#5F6166');
    expect(DEFAULT_THEME.light.line).toBe('#D9D9D5');
    expect(DEFAULT_THEME.light.plate).toBe('#1B1C1E');
  });

  it('keeps valid values and drops invalid ones field by field', () => {
    const t = parseTheme({
      product_name: 'Team AI server',
      accent: '#2E7DFF',
      mode: 'dark',
      font: 'system',
      sign_in_headline: 'Hello there.',
      light: { bg: '#ffffff', fg: 'red', line: '#ccc;background:url(//evil)' },
      dark: { bg: '#000000' },
      logo: { light: '/ui/brand/custom.svg', dark: 'https://evil.example/x.svg' },
    });
    expect(t.productName).toBe('Team AI server');
    expect(t.accent).toBe('#2E7DFF');
    expect(t.mode).toBe('dark');
    expect(t.font).toBe('system');
    expect(t.signInHeadline).toBe('Hello there.');
    expect(t.light.bg).toBe('#ffffff');
    expect(t.light.fg).toBe(DEFAULT_THEME.light.fg);
    expect(t.light.line).toBe(DEFAULT_THEME.light.line);
    expect(t.dark.bg).toBe('#000000');
    expect(t.logo.light).toBe('/ui/brand/custom.svg');
    expect(t.logo.dark).toBeNull();
  });

  it('refuses unknown modes and fonts, control characters and over-long names', () => {
    const t = parseTheme({ mode: 'neon', font: 'Comic Sans', product_name: 'a\u202eb', sign_in_headline: 'x'.repeat(500) });
    expect(t.mode).toBe(DEFAULT_THEME.mode);
    expect(t.font).toBe(DEFAULT_THEME.font);
    expect(t.productName).toBe(DEFAULT_THEME.productName);
    expect(t.signInHeadline).toBe(DEFAULT_THEME.signInHeadline);
  });

  it('allows only same-origin paths and inline images for logos', () => {
    expect(safeAssetUrl('/ui/logo.png')).toBe('/ui/logo.png');
    expect(safeAssetUrl('data:image/png;base64,iVBORw0KGgo=')).toBe('data:image/png;base64,iVBORw0KGgo=');
    for (const bad of ['//evil.example/x.png', 'https://evil.example/x.png', 'javascript:alert(1)', 'data:text/html,hi', '/a\\b', 'logo.png', '/x"y'])
      expect(safeAssetUrl(bad)).toBeNull();
  });
});

describe('applyTheme', () => {
  afterEach(() => {
    document.documentElement.removeAttribute('style');
    document.documentElement.removeAttribute('data-theme');
  });

  it('uses a custom logo as the favicon, and leaves the default icons alone otherwise', () => {
    const link = document.createElement('link');
    link.rel = 'icon';
    link.href = '/ui/brand/favicon.svg';
    document.head.appendChild(link);
    applyTheme(DEFAULT_THEME, { prefersDark: false });
    expect(link.getAttribute('href')).toBe('/ui/brand/favicon.svg');
    applyTheme(parseTheme({ logo: { light: '/ui/files/acme.svg' } }), { prefersDark: false });
    expect(link.getAttribute('href')).toBe('/ui/files/acme.svg');
    link.remove();
  });

  it('writes the palette as CSS variables and sets data-theme', () => {
    applyTheme(parseTheme({ accent: '#16A36A', mode: 'dark', product_name: 'Acme' }), { prefersDark: false });
    const s = document.documentElement.style;
    expect(document.documentElement.dataset.theme).toBe('dark');
    expect(s.getPropertyValue('--accent')).toBe('#16A36A');
    expect(contrast(s.getPropertyValue('--accent-ink'), '#ffffff')).toBeGreaterThanOrEqual(4.5);
    expect(s.getPropertyValue('--bg')).toBe(DEFAULT_THEME.dark.bg);
    expect(document.title).toBe('Acme');
  });

  it('follows the device in system mode', () => {
    expect(resolveMode('system', true)).toBe('dark');
    expect(resolveMode('system', false)).toBe('light');
    expect(resolveMode('light', true)).toBe('light');
  });
});
