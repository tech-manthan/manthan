// The person's own light, dark or system choice. It wins over the server's `ui.theme.mode` and
// is kept in one cookie, `manthan_theme` (Path=/), shared by the front page, the sign-in pages,
// the console and the web chat. The cookie holds nothing secret: the server reads it to put
// `data-theme` on the page before the first paint. Signed in, the choice is also saved with the
// account (`/v1/me/preferences`, see ./provider.tsx), so it follows the person to other devices.
// No browser storage (tokens-in-memory rule).
import type { Mode, Theme } from './theme';

/** The one theme cookie of every page of the server. */
export const THEME_COOKIE = 'manthan_theme';
/**
 * The web chat's old cookie (Path = the chat base). Read once by the chat, moved into
 * {@link THEME_COOKIE} and deleted: see {@link moveOldChatChoice}.
 */
export const OLD_CHAT_THEME_COOKIE = 'manthan_chat_theme';
const YEAR = 365 * 24 * 3600;

export function parseChoice(v: unknown): Mode | null {
  return v === 'light' || v === 'dark' || v === 'system' ? v : null;
}

/** Every value of the cookie `name` in `doc.cookie`, in order. */
function values(doc: Document, name: string): string[] {
  const out: string[] = [];
  for (const pair of doc.cookie.split(';')) {
    const at = pair.indexOf('=');
    if (at >= 0 && pair.slice(0, at).trim() === name) out.push(pair.slice(at + 1).trim());
  }
  return out;
}

function firstChoice(doc: Document, name: string): Mode | null {
  for (const v of values(doc, name)) {
    const mode = parseChoice(v);
    if (mode) return mode;
  }
  return null;
}

const secure = (loc: Location): string => (loc.protocol === 'https:' ? '; Secure' : '');

/** The saved choice, or null when the person never chose in this browser. */
export function readChoice(doc: Document = document): Mode | null {
  return firstChoice(doc, THEME_COOKIE);
}

/** Remembers the choice for every page of this server: a year, site-wide, SameSite=Lax. */
export function writeChoice(mode: Mode, doc: Document = document, loc: Location = window.location): void {
  doc.cookie = `${THEME_COOKIE}=${mode}; Path=/; Max-Age=${YEAR}; SameSite=Lax${secure(loc)}`;
}

/**
 * Moves a choice from the web chat's old cookie into the shared one, once, and deletes the old
 * cookie (at the chat base and at `/`), so nobody loses the choice they made in the chat. The
 * shared cookie wins when both are set: it is the newer, single choice. Returns the choice in
 * effect afterwards, or null when there is none.
 */
export function moveOldChatChoice(chatBase: string, doc: Document = document, loc: Location = window.location): Mode | null {
  if (values(doc, OLD_CHAT_THEME_COOKIE).length === 0) return readChoice(doc);
  const old = firstChoice(doc, OLD_CHAT_THEME_COOKIE);
  if (old && !readChoice(doc)) writeChoice(old, doc, loc);
  for (const path of new Set([chatBase || '/', '/'])) {
    doc.cookie = `${OLD_CHAT_THEME_COOKIE}=; Path=${path}; Max-Age=0; SameSite=Lax${secure(loc)}`;
  }
  return readChoice(doc) ?? old;
}

/** The server's theme with the person's choice as its mode; no choice keeps the server's mode. */
export function withChoice(theme: Theme, choice: Mode | null): Theme {
  return choice ? { ...theme, mode: choice } : theme;
}

/**
 * Puts a saved light or dark choice on the page before anything renders (the server does too,
 * from the cookie), so there is no flash of the other theme.
 */
export function markSavedChoice(doc: Document = document): void {
  const saved = readChoice(doc);
  if (saved === 'light' || saved === 'dark') doc.documentElement.dataset.theme = saved;
}
