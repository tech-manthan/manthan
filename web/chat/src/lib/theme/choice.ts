// The person's light, dark or system choice. It is saved with their chat settings (so it
// follows them to other devices) and mirrored in the `manthan_chat_theme` cookie, which holds
// nothing secret: the server reads it to put `data-theme` on the page before the first paint,
// and the app reads it at startup. The chat keeps no other state in the browser.
import { base } from '../base';
import type { Mode } from './theme';

export const THEME_COOKIE = 'manthan_chat_theme';
const YEAR = 365 * 24 * 3600;

function isMode(v: unknown): v is Mode {
  return v === 'light' || v === 'dark' || v === 'system';
}

/** The saved choice, or null when the person never chose. */
export function readChoice(doc: Document = document): Mode | null {
  for (const pair of doc.cookie.split(';')) {
    const [name, value] = pair.trim().split('=');
    if (name === THEME_COOKIE && isMode(value)) return value;
  }
  return null;
}

/** Remembers the choice in this browser, for the chat's pages only. */
export function writeChoice(mode: Mode, doc: Document = document, loc: Location = window.location): void {
  const secure = loc.protocol === 'https:' ? '; Secure' : '';
  doc.cookie = `${THEME_COOKIE}=${mode}; Path=${base() || '/'}; Max-Age=${YEAR}; SameSite=Lax${secure}`;
}

export function parseChoice(v: unknown): Mode | null {
  return isMode(v) ? v : null;
}
