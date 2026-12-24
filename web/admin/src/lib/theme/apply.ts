// Writes a theme onto the document: CSS variables on :root through the CSSOM (allowed by the
// CSP, unlike <style> elements or style attributes), `data-theme`, the title and the favicon.
import { accentInk } from './color';
import type { Mode, Palette, Theme } from './theme';

const FONTS = {
  plex: {
    sans: "'IBM Plex Sans', ui-sans-serif, system-ui, sans-serif",
    mono: "'IBM Plex Mono', ui-monospace, SFMono-Regular, Menlo, monospace",
  },
  system: {
    sans: 'ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif',
    mono: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
  },
} as const;

export function resolveMode(mode: Mode, prefersDark: boolean): 'light' | 'dark' {
  return mode === 'system' ? (prefersDark ? 'dark' : 'light') : mode;
}

const kebab = (k: string): string => k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);

export function applyTheme(theme: Theme, opts: { prefersDark: boolean }, doc: Document = document): 'light' | 'dark' {
  const root = doc.documentElement;
  const mode = resolveMode(theme.mode, opts.prefersDark);
  const pal: Palette = mode === 'dark' ? theme.dark : theme.light;
  for (const [k, v] of Object.entries(pal)) root.style.setProperty(`--${kebab(k)}`, v);
  root.style.setProperty('--accent', theme.accent);
  root.style.setProperty('--accent-ink', accentInk(theme.accent));
  root.style.setProperty('--font-sans', FONTS[theme.font].sans);
  root.style.setProperty('--font-mono', FONTS[theme.font].mono);
  root.dataset.theme = mode;
  root.style.colorScheme = mode;
  doc.title = theme.productName;
  // A custom logo (already checked by safeAssetUrl) becomes the tab icon; the bundled
  // favicon files stay when there is none.
  const icon = theme.logo.light ?? theme.logo.dark;
  if (icon) for (const link of doc.querySelectorAll<HTMLLinkElement>('link[rel="icon"]')) link.setAttribute('href', icon);
  return mode;
}
