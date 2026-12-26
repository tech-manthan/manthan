// Where the chat is mounted (`ui.chat_base_path`, default `/chat`), and where the console is
// (`ui.base_path`), where people sign in. Never hard-coded.
//
// 1. The gateway writes `<meta name="manthan-base" content="/ui">` into index.html.
// 2. Without it (e.g. `vite preview`), the base is the folder above the bundle: the entry
//    script lives at `{base}/assets/index-*.js`, so `new URL('..', import.meta.url)`.

/** Normalises a base path: leading slash, no trailing slash, `''` for the root. */
export function normaliseBase(raw: string): string {
  let b = raw.trim();
  if (!b.startsWith('/')) b = `/${b}`;
  b = b.replace(/\/+$/, '');
  return b;
}

/** A base path is a plain absolute path: no scheme, host, `..`, backslashes or odd chars. */
export function isPlainBase(raw: string): boolean {
  return /^\/[A-Za-z0-9._~\-/]*$/.test(raw) && !raw.startsWith('//') && !/(^|\/)\.\.?(\/|$)/.test(raw);
}

/** Reads the base path from the meta tag, else from the module URL. */
export function detectBase(doc: Document = document, moduleUrl: string = import.meta.url): string {
  const meta = doc.querySelector('meta[name="manthan-base"]')?.getAttribute('content')?.trim();
  if (meta && isPlainBase(meta)) return normaliseBase(meta);
  // Dev server: Vite serves under an absolute base (CHAT_DEV_BASE) and modules from /src.
  const viteBase = import.meta.env.BASE_URL;
  if (import.meta.env.DEV && viteBase.startsWith('/') && !import.meta.env.VITEST) return normaliseBase(viteBase);
  try {
    const url = new URL('..', moduleUrl);
    if (url.origin === doc.location.origin) {
      const b = normaliseBase(url.pathname);
      if (isPlainBase(b || '/')) return b;
    }
  } catch {
    // fall through
  }
  return '';
}

let cached: string | undefined;

/** The base path of this page load, e.g. `/ui`. */
export function base(): string {
  cached ??= detectBase();
  return cached;
}

/** For tests. */
export function setBaseForTests(b: string | undefined): void {
  cached = b;
}

let consoleCached: string | undefined;

/** The console's base path (`<meta name="manthan-console">`, default `/ui`). */
export function consoleBase(doc: Document = document): string {
  if (consoleCached !== undefined) return consoleCached;
  const meta = doc.querySelector('meta[name="manthan-console"]')?.getAttribute('content')?.trim();
  const fromEnv = import.meta.env.DEV ? (import.meta.env.VITE_CONSOLE_BASE as string | undefined) : undefined;
  const raw = meta && isPlainBase(meta) ? meta : fromEnv && isPlainBase(fromEnv) ? fromEnv : '/ui';
  consoleCached = normaliseBase(raw);
  return consoleCached;
}

/** The console's sign-in page, coming back to `next` (a path under the chat) afterwards. */
export function signInUrl(next: string): string {
  return `${consoleBase()}/login?next=${encodeURIComponent(next)}`;
}
