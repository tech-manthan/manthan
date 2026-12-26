// The person's own light, dark or system choice for this browser. It wins over the server's
// `ui.theme.mode` and is kept in the `manthan_theme` cookie (Path=/), which holds nothing
// secret: the server reads it to put `data-theme` on the page before the first paint, for the
// front page, the console and the web chat alike. No browser storage (tokens-in-memory rule).
import type { Mode, Theme } from './theme';

/** Shared by the front page, the console and the web chat. */
export const THEME_COOKIE = 'manthan_theme';
/** The web chat's own copy (Path = the chat base), which the chat reads first. */
export const CHAT_THEME_COOKIE = 'manthan_chat_theme';
const YEAR = 365 * 24 * 3600;

export function parseChoice(v: unknown): Mode | null {
  return v === 'light' || v === 'dark' || v === 'system' ? v : null;
}

/** The saved choice, or null when the person never chose in this browser. */
export function readChoice(doc: Document = document): Mode | null {
  for (const pair of doc.cookie.split(';')) {
    const at = pair.indexOf('=');
    if (at < 0) continue;
    if (pair.slice(0, at).trim() === THEME_COOKIE) {
      const mode = parseChoice(pair.slice(at + 1).trim());
      if (mode) return mode;
    }
  }
  return null;
}

/**
 * Remembers the choice for every page of this server. `chat` is the web chat's base path (or
 * `''`): its own copy of the choice is dropped there, so the chat follows this one.
 */
export function writeChoice(mode: Mode, chat = '', doc: Document = document, loc: Location = window.location): void {
  const secure = loc.protocol === 'https:' ? '; Secure' : '';
  doc.cookie = `${THEME_COOKIE}=${mode}; Path=/; Max-Age=${YEAR}; SameSite=Lax${secure}`;
  if (chat) doc.cookie = `${CHAT_THEME_COOKIE}=; Path=${chat}; Max-Age=0; SameSite=Lax${secure}`;
}

/** The server's theme with the person's choice as its mode; no choice keeps the server's mode. */
export function withChoice(theme: Theme, choice: Mode | null): Theme {
  return choice ? { ...theme, mode: choice } : theme;
}
