// Where the SPA is mounted (`ui.base_path`, default `/ui`). Never hard-coded.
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
  // Dev server: Vite serves under an absolute base (MANTHAN_UI_BASE) and modules from /src.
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

/**
 * The web chat's base path (`<meta name="manthan-chat">`), or `''` when the server has no chat
 * page. After signing in, the console may send people back there.
 */
export function chatBase(doc: Document = document): string {
  const meta = doc.querySelector('meta[name="manthan-chat"]')?.getAttribute('content')?.trim();
  return meta && isPlainBase(meta) && meta !== '/' ? normaliseBase(meta) : '';
}
