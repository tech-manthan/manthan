// TanStack Query defaults: retry only what may succeed again (network errors and 5xx, not 4xx),
// no refetch on focus storms, and polling that stops while the tab is hidden.
import { QueryClient } from '@tanstack/react-query';
import { ApiError } from './api/client';

export function shouldRetry(failures: number, error: unknown): boolean {
  if (error instanceof ApiError && error.status < 500) return false;
  return failures < 2;
}

export function makeQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        retry: shouldRetry,
        refetchOnWindowFocus: false,
        refetchIntervalInBackground: false,
        staleTime: 10_000,
      },
      mutations: { retry: false },
    },
  });
}

/** Query keys in one place, so mutations invalidate the right lists. */
export const qk = {
  authConfig: ['auth-config'] as const,
  me: ['me'] as const,
  keys: ['me', 'api-keys'] as const,
  myInvites: ['me', 'invites'] as const,
  stats: ['admin', 'stats'] as const,
  models: ['admin', 'models'] as const,
  usageToday: ['admin', 'usage', 'today'] as const,
  auditToday: ['admin', 'audit', 'today'] as const,
  invitesProbe: ['admin', 'invites', 'probe'] as const,
  myModels: ['v1', 'models'] as const,
};
