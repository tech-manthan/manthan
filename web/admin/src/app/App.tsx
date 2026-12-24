// The app: query client, theme, session restore, router.
import { useEffect, useState } from 'react';
import { QueryClientProvider, type QueryClient } from '@tanstack/react-query';
import { RouterProvider, type RouterHistory } from '@tanstack/react-router';
import { makeQueryClient } from '../lib/query';
import { restoreSession, session, useSession } from '../lib/session';
import { ThemeProvider } from '../lib/theme/provider';
import { createAppRouter, type AppRouter } from './router';
import { Boot } from './shell/states';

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
  const { ready } = useSession();
  useClearOnSignOut(qc);

  useEffect(() => {
    if (restore && !session.get().ready) void restoreSession();
  }, [restore]);
  useEffect(() => {
    if (ready && !router) setRouter(createAppRouter(history));
  }, [ready, router, history]);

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
      <ThemeProvider>{router ? <RouterProvider router={router} /> : <Boot />}</ThemeProvider>
    </QueryClientProvider>
  );
}
