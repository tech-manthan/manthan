// The signed-in user, kept in sync with the API client. The access token itself never leaves
// the client object; this store holds only the user record for rendering and route guards.
import { useSyncExternalStore } from 'react';
import { api } from './api/client';
import type { User } from './api/types';

export interface SessionState {
  user: User | null;
  /** False until the first silent refresh has finished. */
  ready: boolean;
  /** The last sign-out did not reach the server: the refresh cookie may still be valid. */
  signOutFailed: boolean;
}

let state: SessionState = { user: null, ready: false, signOutFailed: false };
const listeners = new Set<() => void>();

export const session = {
  get: (): SessionState => state,
  set(patch: Partial<SessionState>): void {
    state = { ...state, ...patch };
    for (const l of listeners) l();
  },
  subscribe(cb: () => void): () => void {
    listeners.add(cb);
    return () => listeners.delete(cb);
  },
  isAdmin: (): boolean => state.user?.role === 'admin',
};

api.onSession((user) => session.set({ user }));

/** The session state, re-rendering on changes. */
export function useSession(): SessionState {
  return useSyncExternalStore(session.subscribe, session.get, session.get);
}

/** Restores a session from the refresh cookie, once at start. */
export async function restoreSession(): Promise<void> {
  try {
    await api.refresh();
  } catch {
    // Network or server error: stay signed out; pages show their own errors.
  } finally {
    session.set({ ready: true });
  }
}

/**
 * Signs out: `POST /auth/logout` (cookie mode). The access token is dropped locally either way;
 * when the server call fails, `signOutFailed` is set so the UI can say so and retry, because
 * the refresh cookie may still work.
 */
export async function signOut(): Promise<boolean> {
  try {
    await api.logout();
    session.set({ signOutFailed: false });
    return true;
  } catch {
    session.set({ signOutFailed: true });
    return false;
  }
}
