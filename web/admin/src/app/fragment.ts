// Fragment parameters (`#invite=…`, `#token=…`) are read once and then removed from the address
// bar and the history entry, so the secret is not kept in history or shown to onlookers.
// The values are kept in memory for the page that asked (render may run twice in StrictMode).
import { useRouter } from '@tanstack/react-router';
import { useState } from 'react';
import { fragmentParams } from '../lib/nav';

const taken = new Map<string, string>();

export function useFragmentParam(name: string): string {
  const router = useRouter();
  const [value] = useState(() => {
    const loc = router.history.location;
    const key = `${loc.pathname}#${name}`;
    if (loc.hash && loc.hash !== '#') {
      const v = fragmentParams(loc.hash).get(name) ?? '';
      taken.set(key, v);
      router.history.replace(`${loc.pathname}${loc.search ?? ''}`);
    }
    return taken.get(key) ?? '';
  });
  return value;
}

/** For tests. */
export function forgetFragments(): void {
  taken.clear();
}
