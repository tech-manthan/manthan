// The client: configuration, the request core (auth, timeouts, retries with backoff honouring
// Retry-After, typed errors, one token refresh), and the resource tree. No telemetry: the only
// requests it sends are the ones you call.

import {
  APIConnectionError,
  APITimeoutError,
  ManthanError,
  errorFromResponse,
} from './errors.ts';
import { OPERATIONS, type OperationId } from './generated/tables.ts';
import type { Page, TokenResponse } from './generated/types.ts';
import { Admin } from './resources/admin.ts';
import {
  ApiKeys,
  Auth,
  Chat,
  Completions,
  Embeddings,
  Flags,
  Invites,
  Me,
  Models,
  Public,
} from './resources/core.ts';
import { Stream } from './streaming.ts';

/** Environment variable with the server address, read when `baseURL` is not given. */
export const ENV_BASE_URL = 'MANTHANSDK_BASE_URL';
/** Environment variable with the API key, read when `apiKey` is not given. */
export const ENV_API_KEY = 'MANTHANSDK_API_KEY';

/** The library version, sent in `user-agent`. */
export const VERSION = '0.0.0';

/** Options of {@link Manthan}. */
export interface ClientOptions {
  /** The server's address (its `public_url`), e.g. `https://manthan.example.ts.net`. A trailing `/v1` is dropped. */
  baseURL?: string | null;
  /** An API key (`mk_live_…`) or an access token. */
  apiKey?: string | null;
  /** Milliseconds per request; for streams, per wait for the next bytes. Default 600 000. */
  timeout?: number;
  /** Retries on 429, 5xx (except 501) and connection errors. Default 2. */
  maxRetries?: number;
  /** Headers sent on every request, e.g. `{"x-manthan-org": "org_…"}`. */
  defaultHeaders?: Record<string, string>;
  /** A `fetch` implementation (tests, proxies). Default: the global `fetch`. */
  fetch?: typeof fetch;
}

/** Options of one request. */
export interface RequestOptions {
  /** JSON body. */
  body?: unknown;
  /** Query parameters; `undefined` and `null` values are left out. */
  query?: Record<string, string | number | boolean | null | undefined>;
  /** Extra headers for this request. */
  headers?: Record<string, string>;
  /** Overrides the client's timeout. */
  timeout?: number;
  /** Overrides the client's retries. */
  maxRetries?: number;
  /** Cancels the request. */
  signal?: AbortSignal;
}

function env(name: string): string | undefined {
  const proc = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process;
  const v = proc?.env?.[name];
  return v ? v : undefined;
}

function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) return reject(signal.reason);
    const t = setTimeout(resolve, ms);
    signal?.addEventListener(
      'abort',
      () => {
        clearTimeout(t);
        reject(signal.reason);
      },
      { once: true },
    );
  });
}

/** Seconds of a `Retry-After` header (delta seconds or an HTTP date), or null. */
export function parseRetryAfter(value: string | null, now = Date.now()): number | null {
  if (value === null || value.trim() === '') return null;
  const n = Number(value);
  if (Number.isFinite(n)) return Math.max(0, n);
  const date = Date.parse(value);
  return Number.isNaN(date) ? null : Math.max(0, (date - now) / 1000);
}

/** Wait before retry `attempt` (0-based): Retry-After if given (at most 60 s), else backoff. */
export function retryDelayMs(attempt: number, retryAfter: string | null): number {
  const s = parseRetryAfter(retryAfter);
  if (s !== null) return Math.min(s, 60) * 1000;
  const base = Math.min(500 * 2 ** attempt, 8000);
  return base * (1 - Math.random() * 0.25);
}

/** Statuses worth retrying. */
export function retryable(status: number): boolean {
  return status === 429 || (status >= 500 && status !== 501);
}

/** The Manthan Server client. */
export class Manthan {
  readonly baseURL: string;
  /** The bearer credential: an API key or an access token. */
  apiKey: string | null;
  /** The refresh token after {@link Auth.login}, used once when an access token expires. */
  refreshToken: string | null = null;
  readonly timeout: number;
  readonly maxRetries: number;
  private readonly defaultHeaders: Record<string, string>;
  private readonly fetchImpl: typeof fetch;

  readonly chat: Chat;
  readonly completions: Completions;
  readonly embeddings: Embeddings;
  readonly models: Models;
  readonly me: Me;
  readonly apiKeys: ApiKeys;
  readonly invites: Invites;
  readonly flags: Flags;
  readonly auth: Auth;
  readonly public: Public;
  readonly admin: Admin;

  constructor(options: ClientOptions = {}) {
    const base = options.baseURL ?? env(ENV_BASE_URL);
    if (!base) {
      throw new ManthanError(`no server address: pass baseURL or set ${ENV_BASE_URL}`);
    }
    this.baseURL = base.replace(/\/+$/, '').replace(/\/v1$/, '');
    this.apiKey = options.apiKey ?? env(ENV_API_KEY) ?? null;
    this.timeout = options.timeout ?? 600_000;
    this.maxRetries = options.maxRetries ?? 2;
    this.defaultHeaders = options.defaultHeaders ?? {};
    const f = options.fetch ?? globalThis.fetch;
    if (!f) throw new ManthanError('no fetch: pass options.fetch');
    this.fetchImpl = f.bind(globalThis);

    this.chat = new Chat(this);
    this.completions = new Completions(this);
    this.embeddings = new Embeddings(this);
    this.models = new Models(this);
    this.me = new Me(this);
    this.apiKeys = new ApiKeys(this);
    this.invites = new Invites(this);
    this.flags = new Flags(this);
    this.auth = new Auth(this);
    this.public = new Public(this);
    this.admin = new Admin(this);
  }

  /** A JSON request; resolves to the parsed body (`undefined` for 204). */
  async request<T>(method: string, path: string, options: RequestOptions = {}): Promise<T> {
    const { response, controller, timer } = await this.send(method, path, options);
    try {
      if (response.status === 204) {
        await response.body?.cancel();
        return undefined as T;
      }
      const text = await response.text();
      return (text ? JSON.parse(text) : undefined) as T;
    } catch (e) {
      if (e instanceof SyntaxError) throw new APIConnectionError('the server sent a body that is not JSON', { cause: e });
      if (controller.signal.aborted && !options.signal?.aborted) {
        throw new APITimeoutError(`request took longer than ${options.timeout ?? this.timeout} ms`, { cause: e });
      }
      throw e;
    } finally {
      clearTimeout(timer);
    }
  }

  /** A streaming request: resolves once the response headers arrived. */
  async stream<T>(method: string, path: string, options: RequestOptions = {}): Promise<Stream<T>> {
    const headers = { accept: 'text/event-stream', ...options.headers };
    const { response, controller, timer } = await this.send(method, path, { ...options, headers });
    clearTimeout(timer);
    return new Stream<T>(response, controller, options.timeout ?? this.timeout);
  }

  /** Every item of a list endpoint, following `last_id` page by page. */
  async *paginate<T>(path: string, query: RequestOptions['query'] = {}): AsyncGenerator<T> {
    let after: string | null | undefined = (query.after as string | undefined) ?? undefined;
    for (;;) {
      const page: Page<T> = await this.request('GET', path, { query: { ...query, after } });
      yield* page.data;
      if (!page.has_more || !page.last_id) return;
      after = page.last_id;
    }
  }

  /**
   * Calls any operation of the HTTP API by its operation id (see `OPERATIONS`), filling
   * `{name}` segments of the path from `params`. Operations with `available: false` are
   * placeholders on the server: they answer 403 `feature_disabled` or 501 for now.
   */
  call<T = unknown>(
    operationId: OperationId,
    params: Record<string, string> = {},
    options: RequestOptions = {},
  ): Promise<T> {
    const op = OPERATIONS[operationId];
    const path = op.path.replace(/\{([^}]+)\}/g, (_, name: string) => {
      const v = params[name];
      if (v === undefined) throw new ManthanError(`${operationId}: missing path parameter ${name}`);
      return encodeURIComponent(v);
    });
    return this.request<T>(op.method, path, options);
  }

  /** Builds the URL of a path and query. */
  url(path: string, query?: RequestOptions['query']): string {
    const url = new URL(this.baseURL + (path.startsWith('/') ? path : `/${path}`));
    for (const [k, v] of Object.entries(query ?? {})) {
      if (v !== undefined && v !== null) url.searchParams.set(k, String(v));
    }
    return url.toString();
  }

  private headers(extra: Record<string, string> | undefined, json: boolean): Headers {
    const h = new Headers({ 'user-agent': `manthan-client-typescript/${VERSION}`, accept: 'application/json' });
    for (const [k, v] of Object.entries(this.defaultHeaders)) h.set(k, v);
    if (json) h.set('content-type', 'application/json');
    if (this.apiKey) h.set('authorization', `Bearer ${this.apiKey}`);
    for (const [k, v] of Object.entries(extra ?? {})) h.set(k, v);
    return h;
  }

  /** Sends with retries; resolves to a 2xx response, rejects with a typed error. */
  private async send(
    method: string,
    path: string,
    options: RequestOptions,
  ): Promise<{ response: Response; controller: AbortController; timer: ReturnType<typeof setTimeout> }> {
    const maxRetries = options.maxRetries ?? this.maxRetries;
    const timeout = options.timeout ?? this.timeout;
    const url = this.url(path, options.query);
    const body = options.body === undefined ? undefined : JSON.stringify(options.body);
    let refreshed = false;
    for (let attempt = 0; ; attempt += 1) {
      const controller = new AbortController();
      const onAbort = () => controller.abort(options.signal?.reason);
      options.signal?.addEventListener('abort', onAbort, { once: true });
      let timedOut = false;
      const timer = setTimeout(() => {
        timedOut = true;
        controller.abort();
      }, timeout);
      let response: Response;
      try {
        response = await this.fetchImpl(url, {
          method,
          headers: this.headers(options.headers, body !== undefined),
          body,
          signal: controller.signal,
        });
      } catch (e) {
        clearTimeout(timer);
        if (options.signal?.aborted) throw e;
        const err = timedOut
          ? new APITimeoutError(`request took longer than ${timeout} ms`, { cause: e })
          : new APIConnectionError(`could not reach ${this.baseURL}: ${(e as Error).message}`, { cause: e });
        if (attempt < maxRetries) {
          await sleep(retryDelayMs(attempt, null), options.signal);
          continue;
        }
        throw err;
      }
      if (response.ok) return { response, controller, timer };
      const raw = await response.text().catch(() => '');
      clearTimeout(timer);
      const error = errorFromResponse(response.status, response.headers, raw);
      if (
        error.status === 401 &&
        error.code === 'access_token_expired' &&
        this.refreshToken &&
        !refreshed &&
        path !== '/auth/refresh'
      ) {
        refreshed = true;
        await this.refresh();
        attempt -= 1;
        continue;
      }
      if (retryable(response.status) && attempt < maxRetries) {
        await sleep(retryDelayMs(attempt, response.headers.get('retry-after')), options.signal);
        continue;
      }
      throw error;
    }
  }

  /** Exchanges the refresh token for a new access token (and refresh token). */
  async refresh(): Promise<TokenResponse> {
    if (!this.refreshToken) throw new ManthanError('no refresh token: sign in with auth.login first');
    const tokens = await this.request<TokenResponse>('POST', '/auth/refresh', {
      body: { refresh_token: this.refreshToken, token_delivery: 'body' },
      maxRetries: 0,
    });
    this.useTokens(tokens);
    return tokens;
  }

  /** Uses the tokens of a sign-in or refresh for the next requests. */
  useTokens(tokens: TokenResponse): void {
    this.apiKey = tokens.access_token;
    this.refreshToken = tokens.refresh_token ?? this.refreshToken;
  }
}

