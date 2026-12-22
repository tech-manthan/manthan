// A small history-API router. All in-app URLs are `{base}{route}`; the gateway serves
// index.html for any path under the base, so deep links and reloads work.
import { base } from './base';
import { resolveTarget, routeOf, safeNext } from './nav';

class Location {
  path = $state('/');
  search = $state('');
  hash = $state('');

  sync(): void {
    this.path = routeOf(window.location.pathname, base()) ?? '/';
    this.search = window.location.search;
    this.hash = window.location.hash;
  }

  get query(): URLSearchParams {
    return new URLSearchParams(this.search);
  }
}

export const loc = new Location();

/** The full URL path for an app route, e.g. `href('/admin/users')` → `/ui/admin/users`. */
export function href(route: string): string {
  return `${base()}${route.startsWith('/') ? route : `/${route}`}`;
}

/** Navigates to an app route (or a full path already under the base). */
export function navigate(to: string, opts: { replace?: boolean } = {}): void {
  const full = resolveTarget(to, base(), window.location.origin);
  if (opts.replace) window.history.replaceState(null, '', full);
  else window.history.pushState(null, '', full);
  loc.sync();
  window.scrollTo?.(0, 0);
}

/** Goes to the `next` query parameter if it is a safe in-app path, else home. */
export function navigateNext(raw: string | null): void {
  navigate(safeNext(raw, base(), window.location.origin), { replace: true });
}

/** Removes the fragment (which may hold a token) from the address bar and history entry. */
export function clearFragment(): void {
  if (window.location.hash) {
    window.history.replaceState(null, '', window.location.pathname + window.location.search);
    loc.sync();
  }
}

/**
 * Client-side navigation for plain clicks on same-origin links under the base path, by event
 * delegation on the document (so pages use ordinary `<a href={href('/x')}>`).
 */
export function interceptLinks(e: MouseEvent): void {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  const a = (e.target as Element | null)?.closest?.('a[href]');
  if (!(a instanceof HTMLAnchorElement) || a.target || a.hasAttribute('download')) return;
  const url = new URL(a.href, window.location.href);
  if (url.origin !== window.location.origin || routeOf(url.pathname, base()) === null) return;
  if (url.pathname === window.location.pathname && url.search === window.location.search && url.hash) return;
  e.preventDefault();
  navigate(url.pathname + url.search);
}

export function startRouter(): void {
  loc.sync();
  window.addEventListener('popstate', () => loc.sync());
  document.addEventListener('click', interceptLinks);
}
