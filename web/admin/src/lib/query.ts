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
  signInMethods: ['auth', 'providers'] as const,
  passkeys: ['me', 'passkeys'] as const,
  identities: ['me', 'identities'] as const,
  identityProviders: ['admin', 'identity-providers'] as const,
  connectors: ['admin', 'connectors'] as const,
  publicInfo: ['public', 'info'] as const,
  health: ['healthz'] as const,
  ready: ['readyz'] as const,
  me: ['me'] as const,
  clientFlags: ['v1', 'flags'] as const,
  keys: ['me', 'api-keys'] as const,
  myInvites: ['me', 'invites'] as const,
  stats: ['admin', 'stats'] as const,
  emailStatus: ['admin', 'email', 'status'] as const,
  models: ['admin', 'models'] as const,
  workers: ['admin', 'workers'] as const,
  usageToday: ['admin', 'usage', 'today'] as const,
  auditToday: ['admin', 'audit', 'today'] as const,
  invitesProbe: ['admin', 'invites', 'probe'] as const,
  myModels: ['v1', 'models'] as const,
  aliases: ['admin', 'model-aliases'] as const,
  plans: ['admin', 'plans'] as const,
  users: ['admin', 'users'] as const,
  invites: ['admin', 'invites'] as const,
  waitlist: ['admin', 'waitlist'] as const,
  reports: ['admin', 'reports'] as const,
  flags: ['admin', 'flags'] as const,
  flag: (key: string) => ['admin', 'flags', key] as const,
  audit: ['admin', 'audit'] as const,
  usage: ['admin', 'usage'] as const,
  orgs: ['admin', 'orgs'] as const,
  myOrgs: ['v1', 'orgs'] as const,
  org: (id: string) => ['v1', 'orgs', id] as const,
  orgMembers: (id: string) => ['v1', 'orgs', id, 'members'] as const,
  teams: (id: string) => ['v1', 'orgs', id, 'teams'] as const,
  teamMembers: (id: string, team: string) => ['v1', 'orgs', id, 'teams', team, 'members'] as const,
  scimTokens: (id: string) => ['v1', 'orgs', id, 'scim-tokens'] as const,
  catalog: ['admin', 'catalog'] as const,
  downloads: ['admin', 'catalog', 'downloads'] as const,
};
