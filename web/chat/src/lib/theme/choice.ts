// The person's light, dark or system choice. It is saved with their chat settings (so it
// follows them to other devices) and mirrored in the `manthan_chat_theme` cookie, which holds
// nothing secret: the server reads it to put `data-theme` on the page before the first paint,
// and the app reads it at startup. Without a chat choice, the chat follows the `manthan_theme`
// cookie, the choice made on the front page or in the console; a choice made here is written
// there too, so it is one choice across the server's pages. The chat keeps no other state in
// the browser.
import { base } from '../base';
import type { Mode } from './theme';

export const THEME_COOKIE = 'manthan_chat_theme';
/** Shared with the front page and the console (Path=/). */
export const SHARED_THEME_COOKIE = 'manthan_theme';
const YEAR = 365 * 24 * 3600;

function isMode(v: unknown): v is Mode {
  return v === 'light' || v === 'dark' || v === 'system';
}

function cookie(doc: Document, name: string): Mode | null {
  for (const pair of doc.cookie.split(';')) {
    const at = pair.indexOf('=');
    if (at < 0 || pair.slice(0, at).trim() !== name) continue;
    const value = pair.slice(at + 1).trim();
    if (isMode(value)) return value;
  }
  return null;
}

/** The saved choice: the chat's own, else the shared one, or null when the person never chose. */
export function readChoice(doc: Document = document): Mode | null {
  return cookie(doc, THEME_COOKIE) ?? cookie(doc, SHARED_THEME_COOKIE);
}

/** Remembers the choice in this browser, for the chat and for the server's other pages. */
export function writeChoice(mode: Mode, doc: Document = document, loc: Location = window.location): void {
  const secure = loc.protocol === 'https:' ? '; Secure' : '';
  doc.cookie = `${THEME_COOKIE}=${mode}; Path=${base() || '/'}; Max-Age=${YEAR}; SameSite=Lax${secure}`;
  doc.cookie = `${SHARED_THEME_COOKIE}=${mode}; Path=/; Max-Age=${YEAR}; SameSite=Lax${secure}`;
}

export function parseChoice(v: unknown): Mode | null {
  return isMode(v) ? v : null;
}
