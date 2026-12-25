// HTTP client for the Manthan API (docs/specs/api.md § Browser sessions, cookies and CSRF).
//
// - The access token lives only in this object (memory). Nothing is written to localStorage,
//   sessionStorage or IndexedDB.
// - The refresh token is the HttpOnly cookie `manthan_refresh` (Path=/auth); only
//   `/auth/refresh` and `/auth/logout` read it, and they need the `x-csrf-token` header equal to
//   the CSRF cookie, which is readable (`__Host-manthan_csrf`, or `manthan_csrf` on loopback http).
// - At most one refresh runs at a time (test `spa_refresh_is_single_flight`): within a
//   tab one shared promise, across tabs a Web Lock, so two tabs never present the same token.
// - API URLs are same-origin absolute paths (`/auth/…`, `/v1/…`, `/admin/…`); no host is named.
import type { ApiErrorBody, MfaRequired, TokenResponse, User } from './types';

/** True for the 202 answer of a sign-in route that needs a second step. */
export function isMfaRequired(res: unknown): res is MfaRequired {
  return typeof res === 'object' && res !== null && (res as { status?: unknown }).status === 'mfa_required';
}

/** An error answer from the API, in the ADR-0012 body. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string | null;
  readonly type: string;
  readonly param: string | null;
  readonly retryAfter: number | null;

  constructor(status: number, body: Partial<ApiErrorBody['error']>, retryAfter: number | null = null) {
    super(body.message || `Request failed (HTTP ${status}).`);
    this.name = 'ApiError';
    this.status = status;
    this.code = body.code ?? null;
    this.type = body.type ?? 'error';
    this.param = body.param ?? null;
    this.retryAfter = retryAfter;
  }
}

export type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';
export type Query = Record<string, string | number | boolean | null | undefined>;

export interface RequestOptions {
  body?: unknown;
  query?: Query;
  /** Send the access token (default true). */
  auth?: boolean;
}

export type Fetch = (input: string, init: RequestInit) => Promise<Response>;

const LOCK_NAME = 'manthan-refresh';
/** Wait for the refresh lock at most this long (well inside the server's 10 s replay window). */
const LOCK_WAIT_MS = 3000;

/**
 * The CSRF cookie's name for this page: `__Host-manthan_csrf` on https, and `manthan_csrf`
 * only on plain http (loopback development, api.md § Browser sessions). On https the
 * unprefixed name is never read, so a cookie planted by a sibling host cannot be used.
 */
export function csrfCookieName(protocol: string): string {
  return protocol === 'http:' ? 'manthan_csrf' : '__Host-manthan_csrf';
}

/** The value is base64url; anything else is treated as absent. */
const CSRF_VALUE = /^[A-Za-z0-9_-]{16,256}={0,2}$/;

/**
 * Reads the CSRF cookie (not HttpOnly by design) by exact name, whatever the cookie order.
 * The value is used as is (no percent-decoding); a malformed value counts as absent.
 */
export function readCsrfCookie(cookie: string, protocol: string): string | null {
  const want = csrfCookieName(protocol);
  for (const part of cookie.split(';')) {
    const i = part.indexOf('=');
    if (i < 0) continue;
    if (part.slice(0, i).trim() !== want) continue;
    const value = part.slice(i + 1).trim();
    return CSRF_VALUE.test(value) ? value : null;
  }
  return null;
}

/** Builds `path?query`, skipping empty values. */
export function withQuery(path: string, query?: Query): string {
  if (!query) return path;
  const qs = new URLSearchParams();
  for (const [k, v] of Object.entries(query)) {
    if (v === undefined || v === null || v === '') continue;
    qs.set(k, String(v));
  }
  const s = qs.toString();
  return s ? `${path}?${s}` : path;
}

export class ApiClient {
  /** The organisation the chat acts in (`X-Manthan-Org`), or null for personal chats. */
  org: string | null = null;
  private accessToken: string | null = null;
  private csrfToken: string | null = null;
  /** Bumped on every new access token, so a 401 for an older token just retries. */
  private generation = 0;
  private refreshing: Promise<TokenResponse | null> | null = null;
  private listeners = new Set<(user: User | null) => void>();

  constructor(
    private readonly fetchFn: Fetch = (i, init) => fetch(i, init),
    private readonly cookies: () => string = () => (typeof document === 'undefined' ? '' : document.cookie),
    private readonly locks: LockManager | undefined = typeof navigator === 'undefined' ? undefined : navigator.locks,
    private readonly protocol: () => string = () => (typeof location === 'undefined' ? 'https:' : location.protocol),
    /** How long to wait for the cross-tab refresh lock before refreshing without it. */
    private readonly lockWaitMs: number = LOCK_WAIT_MS,
  ) {}

  /** Called with the user after login/refresh, and with `null` when the session ends. */
  onSession(cb: (user: User | null) => void): () => void {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  }

  get loggedIn(): boolean {
    return this.accessToken !== null;
  }

  /** Stores the tokens of a cookie-mode token response (login, sign-up, refresh). */
  acceptTokens(res: TokenResponse): void {
    this.accessToken = res.access_token;
    if (res.csrf_token) this.csrfToken = res.csrf_token;
    this.generation += 1;
    for (const l of this.listeners) l(res.user);
  }

  /** Forgets the session locally. */
  clear(): void {
    this.accessToken = null;
    this.csrfToken = null;
    this.generation += 1;
    for (const l of this.listeners) l(null);
  }

  private csrf(): string {
    return readCsrfCookie(this.cookies(), this.protocol()) ?? this.csrfToken ?? '';
  }

  private async send(method: Method, path: string, opts: RequestOptions, csrf = false): Promise<Response> {
    const headers: Record<string, string> = { accept: 'application/json' };
    let body: string | undefined;
    if (method !== 'GET' && method !== 'DELETE') {
      headers['content-type'] = 'application/json';
      body = JSON.stringify(opts.body ?? {});
    }
    if (opts.auth !== false && this.accessToken) headers.authorization = `Bearer ${this.accessToken}`;
    if (opts.auth !== false && this.org) headers['x-manthan-org'] = this.org;
    if (csrf) headers['x-csrf-token'] = this.csrf();
    return this.fetchFn(withQuery(path, opts.query), {
      method,
      headers,
      body,
      credentials: 'same-origin',
      cache: 'no-store',
      redirect: 'error',
    });
  }

  private static async parse<T>(res: Response): Promise<T> {
    if (res.status === 204) return undefined as T;
    const text = await res.text();
    let json: unknown = undefined;
    if (text) {
      try {
        json = JSON.parse(text);
      } catch {
        json = undefined;
      }
    }
    if (!res.ok) {
      const err = (json as ApiErrorBody | undefined)?.error ?? {};
      const ra = Number(res.headers.get('retry-after'));
      throw new ApiError(res.status, err, Number.isFinite(ra) && ra > 0 ? ra : null);
    }
    return json as T;
  }

  /**
   * Calls the API. On 401 `access_token_expired` (or `invalid_access_token` after a server
   * restart) it refreshes once, shared with every other caller, and retries.
   */
  async request<T>(method: Method, path: string, opts: RequestOptions = {}): Promise<T> {
    const gen = this.generation;
    const res = await this.send(method, path, opts);
    if (res.status === 401 && opts.auth !== false && gen > 0) {
      const err = await res
        .clone()
        .json()
        .catch(() => ({}));
      const code = (err as ApiErrorBody).error?.code;
      if (code === 'access_token_expired' || code === 'invalid_access_token') {
        // Someone already refreshed since this request was sent: just retry.
        const ok = gen !== this.generation ? this.loggedIn : (await this.refresh()) !== null;
        if (ok) return ApiClient.parse<T>(await this.send(method, path, opts));
      }
    }
    return ApiClient.parse<T>(res);
  }

  /** Refreshes the session from the cookie. Single-flight; resolves `null` when logged out. */
  refresh(): Promise<TokenResponse | null> {
    this.refreshing ??= this.refreshSerialised().finally(() => {
      this.refreshing = null;
    });
    return this.refreshing;
  }

  /**
   * Runs the refresh inside the cross-tab Web Lock. If the lock is not granted within
   * `lockWaitMs` (some embedded and headless browsers never settle `navigator.locks.request`),
   * or the lock API throws, the refresh runs without it rather than leaving the app on
   * "Loading…" forever. A duplicate refresh that this lets through is still safe: the
   * server's idempotent replay window (`auth.session.refresh_replay_window`, 10 s by default)
   * answers the same old token from the same client with the same successor.
   */
  private refreshSerialised(): Promise<TokenResponse | null> {
    const run = (): Promise<TokenResponse | null> => this.refreshNow();
    const locks = this.locks;
    if (!locks?.request) return run();
    return new Promise<TokenResponse | null>((resolve, reject) => {
      let started = false;
      let unlocked = false;
      const abort = typeof AbortController === 'undefined' ? undefined : new AbortController();
      const withoutLock = (): void => {
        unlocked = true;
        abort?.abort();
        run().then(resolve, reject);
      };
      const timer = setTimeout(() => {
        if (!started) withoutLock();
      }, this.lockWaitMs);
      const granted = (): Promise<TokenResponse | null> => {
        if (unlocked) return Promise.resolve(null); // granted too late: the refresh already ran
        started = true;
        clearTimeout(timer);
        return run();
      };
      let held: Promise<TokenResponse | null>;
      try {
        held = locks.request(LOCK_NAME, abort ? { mode: 'exclusive', signal: abort.signal } : { mode: 'exclusive' }, granted);
      } catch {
        clearTimeout(timer);
        withoutLock();
        return;
      }
      held.then(
        (v) => {
          if (started) resolve(v);
        },
        (e: unknown) => {
          if (started) reject(e);
          else if (!unlocked) {
            clearTimeout(timer);
            withoutLock();
          }
        },
      );
    });
  }

  private async refreshNow(): Promise<TokenResponse | null> {
    try {
      const res = await this.send('POST', '/auth/refresh', { auth: false, body: {} }, true);
      const tokens = await ApiClient.parse<TokenResponse>(res);
      this.acceptTokens(tokens);
      return tokens;
    } catch (e) {
      if (e instanceof ApiError && (e.status === 401 || e.status === 403)) {
        this.clear();
        return null;
      }
      throw e;
    }
  }

  /**
   * A request whose answer is read as it arrives (server-sent events), or a multipart upload.
   * Refreshes once on an expired token, like `request`; an error answer throws `ApiError`.
   */
  async raw(method: Method, path: string, init: { json?: unknown; form?: FormData; signal?: AbortSignal; headers?: Record<string, string> }): Promise<Response> {
    const go = (): Promise<Response> => {
      const headers: Record<string, string> = { accept: init.form ? 'application/json' : 'text/event-stream', ...init.headers };
      if (this.accessToken) headers.authorization = `Bearer ${this.accessToken}`;
      if (this.org) headers['x-manthan-org'] = this.org;
      let body: BodyInit | undefined;
      if (init.form) body = init.form;
      else if (init.json !== undefined) {
        headers['content-type'] = 'application/json';
        body = JSON.stringify(init.json);
      }
      return this.fetchFn(path, { method, headers, body, credentials: 'same-origin', cache: 'no-store', redirect: 'error', signal: init.signal });
    };
    const gen = this.generation;
    let res = await go();
    if (res.status === 401 && gen > 0) {
      const ok = gen !== this.generation ? this.loggedIn : (await this.refresh()) !== null;
      if (ok) res = await go();
    }
    if (!res.ok) return ApiClient.parse<Response>(res);
    return res;
  }

  /** `POST /auth/logout` in cookie mode. Clears the local session whatever the answer, and throws when the server call failed. */
  async logout(): Promise<void> {
    try {
      await ApiClient.parse<void>(await this.send('POST', '/auth/logout', { auth: false, body: {} }, true));
    } finally {
      this.clear();
    }
  }
}

/** The client used by the app. */
export const api = new ApiClient();
