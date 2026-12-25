// The app: query client, theme, session restore, router. At `/` (outside the base path, served
// while the flag features.front_page is on) it shows the public front page to visitors who are
// not signed in, and sends signed-in users on to the console.
import { lazy, Suspense, useEffect, useState } from 'react';
import { QueryClientProvider, type QueryClient } from '@tanstack/react-query';
import { RouterProvider, type RouterHistory } from '@tanstack/react-router';
import { base } from '../lib/base';
import { makeQueryClient } from '../lib/query';
import { restoreSession, session, useSession } from '../lib/session';
import { ThemeProvider } from '../lib/theme/provider';
import { createAppRouter, type AppRouter } from './router';
import { Boot } from './shell/states';

// Its own chunk: console visits never download it.
const FrontPage = lazy(() => import('../features/front/FrontPage').then((m) => ({ default: m.FrontPage })));

/** The page was loaded at `/`, the front door, rather than under the base path. */
export function atFrontDoor(path: string = window.location.pathname): boolean {
  const b = base();
  return b !== '' && path === '/';
}

// Everything cached belongs to one person: drop it when the session ends or changes.
function useClearOnSignOut(qc: QueryClient): void {
  useEffect(() => {
    let last = session.get().user?.id ?? null;
    return session.subscribe(() => {
      const now = session.get().user?.id ?? null;
      if (now !== last) {
        if (last !== null) qc.clear();
        last = now;
      }
    });
  }, [qc]);
}

export function App({ history, queryClient, restore = true }: { history?: RouterHistory; queryClient?: QueryClient; restore?: boolean }) {
  const [qc] = useState(() => queryClient ?? makeQueryClient());
  const [router, setRouter] = useState<AppRouter | null>(null);
  const [front] = useState(() => !history && atFrontDoor());
  const { ready, user } = useSession();
  useClearOnSignOut(qc);

  useEffect(() => {
    if (restore && !session.get().ready) void restoreSession();
  }, [restore]);
  useEffect(() => {
    if (!ready || router) return;
    if (front) {
      if (!session.get().user) return;
      // Signed in: the console, without another page load (the index route picks the home).
      window.history.replaceState(null, '', `${base()}/`);
    }
    setRouter(createAppRouter(history));
  }, [ready, router, history, front, user]);

  // Guards read the session synchronously: re-run them whenever the signed-in user changes.
  useEffect(() => {
    if (!router) return;
    let last = session.get().user?.id ?? null;
    return session.subscribe(() => {
      const now = session.get().user?.id ?? null;
      if (now !== last) {
        last = now;
        void router.invalidate();
      }
    });
  }, [router]);

  return (
    <QueryClientProvider client={qc}>
      <ThemeProvider>
        {router ? (
          <RouterProvider router={router} />
        ) : front && ready && !user ? (
          <Suspense fallback={<Boot />}>
            <FrontPage standalone />
          </Suspense>
        ) : (
          <Boot />
        )}
      </ThemeProvider>
    </QueryClientProvider>
  );
}
