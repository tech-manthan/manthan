// Pure navigation helpers: route matching under the base path and the post-login `next`
// check (T-UI-03, test `spa_login_redirect_accepts_only_relative_paths`).

/**
 * Returns a safe in-app target for a `next` parameter: only a relative path under `base`, or
 * under one of `also` (the web chat's base, same origin), otherwise `{base}/`. Rejects
 * `//host`, `/\host`, schemes, control chars and paths outside the bases, so a crafted login
 * link cannot send the user elsewhere.
 */
export function safeNext(raw: string | null | undefined, base: string, origin: string, also: string[] = []): string {
  const home = `${base}/`;
  if (!raw) return home;
  // Only plain absolute paths: one leading slash, no backslashes, no control or space chars.
  if (!raw.startsWith('/') || raw.startsWith('//') || raw.includes('\\')) return home;
  if (/[\u0000-\u0020\u007f-\u009f]/.test(raw)) return home;
  let url: URL;
  try {
    url = new URL(raw, origin);
  } catch {
    return home;
  }
  if (url.origin !== origin) return home;
  const path = url.pathname;
  const under = (b: string): boolean => b !== '' && (path === b || path.startsWith(`${b}/`));
  if (!under(base) && !(base === '' && path.startsWith('/')) && !also.some(under)) return home;
  // `..` segments are resolved by URL; re-check that the result stayed under the base.
  const out = `${path}${url.search}${url.hash}`;
  // Never hand back something a browser would read as protocol-relative.
  if (out.startsWith('//') || out.includes('\\')) return home;
  return out;
}

/**
 * The full in-app URL for `to`: either an app route (`/admin/users?x=1`) or a full path that
 * is already under the base (`/ui?x=1`, `/ui/account#k`). The pathname is compared without
 * the query and fragment, so `/ui?x=1` is not prefixed a second time.
 */
export function resolveTarget(to: string, base: string, origin: string): string {
  const url = new URL(to, `${origin}/`);
  const underBase = base !== '' && (url.pathname === base || url.pathname.startsWith(`${base}/`));
  const path = underBase ? url.pathname : `${base}${url.pathname}`;
  return `${path}${url.search}${url.hash}`;
}

/** The app route for a full pathname: the part after the base, always starting with `/`. */
export function routeOf(pathname: string, base: string): string | null {
  if (base && pathname !== base && !pathname.startsWith(`${base}/`)) return null;
  const rest = pathname.slice(base.length) || '/';
  return rest.replace(/\/+$/, '') || '/';
}

/** Reads `key=value` pairs from a URL fragment such as `#token=abc`. */
export function fragmentParams(hash: string): URLSearchParams {
  return new URLSearchParams(hash.startsWith('#') ? hash.slice(1) : hash);
}

/** Whether a checked target lies under `other` (then it is another app: a full page load). */
export function isUnder(target: string, other: string): boolean {
  if (!other) return false;
  const path = target.split(/[?#]/)[0] ?? '';
  return path === other || path.startsWith(`${other}/`);
}
