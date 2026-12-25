// The runtime theme (white-label, ADR-0019): every visual token is data. A theme from the server
// is parsed field by field over the built-in default, so a bad value can never inject CSS or make
// the page load something from another origin (CSP: img-src 'self' data:, font-src 'self').
import { isHex } from './color';

export type Mode = 'light' | 'dark' | 'system';
/** Bundled font sets only (font-src 'self'): IBM Plex, or the device's own fonts. */
export type FontSet = 'plex' | 'system';

export interface Palette {
  /** Page ground. */
  bg: string;
  /** Cards, fields and dialogs. */
  surface: string;
  /** Ink: text, primary buttons, rules. */
  fg: string;
  /** Secondary text. */
  muted: string;
  /** Thin rules and borders. */
  line: string;
  /** Field borders. */
  field: string;
  /** The dark instrument plate and its text. */
  plate: string;
  plateFg: string;
  plateMuted: string;
  plateLine: string;
  /** Status text colours (always with words, never colour alone). */
  ok: string;
  err: string;
  /** Code and highlight backgrounds. */
  hl: string;
}

export interface Theme {
  productName: string;
  /** Same-origin paths or data: images; null = the bundled mor pankh mark. */
  logo: { light: string | null; dark: string | null };
  /** Lamps, fills and progress. Text on it uses a derived darker shade. */
  accent: string;
  mode: Mode;
  font: FontSet;
  signInHeadline: string;
  light: Palette;
  dark: Palette;
}

export const DEFAULT_THEME: Theme = Object.freeze({
  productName: 'Manthan',
  logo: { light: null, dark: null },
  accent: '#FF5B1F',
  mode: 'system',
  font: 'plex',
  signInHeadline: 'A private AI server, on hardware you own.',
  light: {
    bg: '#F1F1EF', surface: '#FFFFFF', fg: '#17181A', muted: '#5F6166', line: '#D9D9D5', field: '#8E9095',
    plate: '#1B1C1E', plateFg: '#F1F1EF', plateMuted: '#A3A5A9', plateLine: '#3A3C40',
    ok: '#17734A', err: '#B42318', hl: '#E6E6E2',
  },
  dark: {
    bg: '#121314', surface: '#1B1C1E', fg: '#ECECEA', muted: '#A3A5A9', line: '#34373B', field: '#6B6E73',
    plate: '#1D1F21', plateFg: '#ECECEA', plateMuted: '#A3A5A9', plateLine: '#3A3D41',
    ok: '#5CC48A', err: '#F97066', hl: '#26282B',
  },
}) as Theme;

const PALETTE_KEYS = Object.keys(DEFAULT_THEME.light) as (keyof Palette)[];
/** Server names in snake_case for the camelCase palette keys. */
const snake = (k: string): string => k.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);

/** Plain text: 1–max characters, no control or bidi-override characters. */
function text(v: unknown, max: number): string | null {
  if (typeof v !== 'string') return null;
  const s = v.trim();
  if (!s || s.length > max || /[\u0000-\u001f\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/.test(s)) return null;
  return s;
}

/**
 * A logo URL the page may load: an absolute same-origin path made of URL-safe characters, or a
 * base64 PNG/SVG/WebP data URL. Never another origin, a scheme, or a relative path.
 */
export function safeAssetUrl(v: unknown): string | null {
  if (typeof v !== 'string' || v.length > 200_000) return null;
  if (/^data:image\/(png|svg\+xml|webp);base64,[A-Za-z0-9+/]+=*$/.test(v)) return v;
  if (/^\/(?!\/)[A-Za-z0-9._~\-/]*$/.test(v) && !/(^|\/)\.\.?(\/|$)/.test(v)) return v;
  return null;
}

function palette(raw: unknown, base: Palette): Palette {
  const src = raw && typeof raw === 'object' && !Array.isArray(raw) ? (raw as Record<string, unknown>) : {};
  const out = { ...base };
  for (const k of PALETTE_KEYS) {
    const v = src[k] ?? src[snake(k)];
    if (isHex(v)) out[k] = v;
  }
  return out;
}

/** Builds a theme from untrusted JSON (server `theme` object), keeping only valid fields. */
export function parseTheme(raw: unknown): Theme {
  const d = DEFAULT_THEME;
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return { ...d, logo: { ...d.logo }, light: { ...d.light }, dark: { ...d.dark } };
  const r = raw as Record<string, unknown>;
  const logo = r.logo && typeof r.logo === 'object' ? (r.logo as Record<string, unknown>) : {};
  const mode = r.mode === 'light' || r.mode === 'dark' || r.mode === 'system' ? r.mode : d.mode;
  const font = r.font === 'plex' || r.font === 'system' ? r.font : d.font;
  return {
    productName: text(r.product_name ?? r.productName, 60) ?? d.productName,
    logo: { light: safeAssetUrl(logo.light), dark: safeAssetUrl(logo.dark) },
    accent: isHex(r.accent) ? r.accent : d.accent,
    mode,
    font,
    signInHeadline: text(r.sign_in_headline ?? r.signInHeadline, 120) ?? d.signInHeadline,
    light: palette(r.light, d.light),
    dark: palette(r.dark, d.dark),
  };
}
