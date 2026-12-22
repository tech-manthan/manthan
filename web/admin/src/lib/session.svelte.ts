// The signed-in user, kept in sync with the API client. The access token itself never leaves
// the client object; this only holds the user record for rendering and route guards.
import { api } from './api/client';
import type { User } from './api/types';

class Session {
  user = $state<User | null>(null);
  /** False until the first silent refresh has finished. */
  ready = $state(false);
  /** The last sign-out did not reach the server: the refresh cookie may still be valid. */
  signOutFailed = $state(false);

  get isAdmin(): boolean {
    return this.user?.role === 'admin';
  }
}

export const session = new Session();

api.onSession((u) => {
  session.user = u;
});

/** Restores a session from the refresh cookie, once at start. */
export async function restoreSession(): Promise<void> {
  try {
    await api.refresh();
  } catch {
    // Network or server error: stay logged out; pages show their own errors.
  } finally {
    session.ready = true;
  }
}

/**
 * Signs out: `POST /auth/logout` (cookie mode). The access token is dropped locally either
 * way; when the server call fails, `signOutFailed` is set so the UI can say so and retry,
 * because the refresh cookie may still work.
 */
export async function signOut(): Promise<boolean> {
  try {
    await api.logout();
    session.signOutFailed = false;
    return true;
  } catch {
    session.signOutFailed = true;
    return false;
  }
}
