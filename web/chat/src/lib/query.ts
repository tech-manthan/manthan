// Query client and keys.
import { QueryClient } from '@tanstack/react-query';
import { ApiError } from './api/client';

export const qk = {
  authConfig: ['auth-config'] as const,
  me: ['me'] as const,
  flags: ['flags'] as const,
  models: ['models'] as const,
  chats: (q: unknown) => ['chats', q] as const,
  chatsAll: ['chats'] as const,
  chat: (id: string) => ['chat', id] as const,
  artifacts: (id: string) => ['artifacts', id] as const,
  shares: (id: string) => ['shares', id] as const,
  projects: ['projects'] as const,
  project: (id: string) => ['project', id] as const,
  settings: ['chat-settings'] as const,
  memory: ['memory'] as const,
  file: (id: string) => ['file', id] as const,
};

export function makeQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        staleTime: 15_000,
        refetchOnWindowFocus: false,
        retry: (n, e) => !(e instanceof ApiError && e.status < 500) && n < 2,
      },
    },
  });
}
