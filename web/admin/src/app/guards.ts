// Route guards, run in `beforeLoad` against the session store (synchronous: the session is
// restored before the router starts). A signed-out visitor goes to the sign-in page with a
// relative `next` (checked again by `safeNext` after sign-in, T-UI-03).
import { redirect, type ParsedLocation } from '@tanstack/react-router';
import { base } from '../lib/base';
import { session } from '../lib/session';

/** The full in-app path of a router location (with the base path), for `next`. */
export function fullPath(location: ParsedLocation): string {
  return `${base()}${location.pathname}${location.searchStr ?? ''}`;
}

export function requireUser({ location }: { location: ParsedLocation }): void {
  if (!session.get().user) {
    throw redirect({ to: '/login', search: { next: fullPath(location) }, replace: true });
  }
}

/** Where `/` goes: the Overview for admins, Keys for members, sign-in otherwise. */
export function homeFor(): '/admin' | '/keys' | '/login' {
  const u = session.get().user;
  if (!u) return '/login';
  return u.role === 'admin' ? '/admin' : '/keys';
}
