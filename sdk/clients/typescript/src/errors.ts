// Typed errors. The class follows the HTTP status (as in the OpenAI library); `code` is the
// server's stable error code (docs: Reference > Errors), so callers can branch on it.

import { ERROR_CODES } from './generated/tables.ts';

/** The base of every error this library throws. */
export class ManthanError extends Error {
  override name = 'ManthanError';
}

/** What the server said about an error. */
export interface ErrorDetails {
  message: string;
  type: string | null;
  code: string | null;
  param: string | null;
}

/** The server answered with an error status, or sent an error inside a stream. */
export class APIError extends ManthanError {
  override name = 'APIError';
  /** HTTP status; for an error inside a stream, the status its code stands for. */
  readonly status: number;
  /** Stable error code such as `model_not_found`; `null` for a body without one. */
  readonly code: string | null;
  /** Error type such as `not_found_error`. */
  readonly type: string | null;
  /** The request field the error is about, as a JSON path. */
  readonly param: string | null;
  /** `x-request-id` of the response (quote it when reporting a problem). */
  readonly requestId: string | null;
  /** Response headers (empty for an error inside a stream). */
  readonly headers: Headers;
  /** The parsed body, or its text when it was not JSON. */
  readonly body: unknown;
  /** True when the error arrived inside a stream, after the response had started. */
  readonly inStream: boolean;

  constructor(
    status: number,
    details: ErrorDetails,
    options: { headers?: Headers; body?: unknown; inStream?: boolean } = {},
  ) {
    super(details.message);
    this.status = status;
    this.code = details.code;
    this.type = details.type;
    this.param = details.param;
    this.headers = options.headers ?? new Headers();
    this.requestId = this.headers.get('x-request-id');
    this.body = options.body;
    this.inStream = options.inStream ?? false;
  }
}

/** 400 (and 413, 415, 421). */
export class BadRequestError extends APIError {
  override name = 'BadRequestError';
}
/** 401: missing, invalid or expired credentials. */
export class AuthenticationError extends APIError {
  override name = 'AuthenticationError';
}
/** 403: signed in, but not allowed. */
export class PermissionDeniedError extends APIError {
  override name = 'PermissionDeniedError';
}
/** 403 `feature_disabled`: a flag turns the route or capability off; `flag` names it. */
export class FeatureDisabledError extends PermissionDeniedError {
  override name = 'FeatureDisabledError';
  /** The flag that is off. */
  get flag(): string | null {
    return this.param;
  }
}
/** 404. */
export class NotFoundError extends APIError {
  override name = 'NotFoundError';
}
/** 409. */
export class ConflictError extends APIError {
  override name = 'ConflictError';
}
/** 422. */
export class UnprocessableEntityError extends APIError {
  override name = 'UnprocessableEntityError';
}
/** 429: a rate, quota, concurrency or queue limit. */
export class RateLimitError extends APIError {
  override name = 'RateLimitError';
  /** Seconds from `Retry-After`, when the server sent it. */
  get retryAfter(): number | null {
    const v = this.headers.get('retry-after');
    const n = v === null ? NaN : Number(v);
    return Number.isFinite(n) ? n : null;
  }
}
/** 5xx. */
export class InternalServerError extends APIError {
  override name = 'InternalServerError';
}
/** 501 `not_implemented`: the server has this route, but the feature is not built yet. */
export class NotAvailableYetError extends InternalServerError {
  override name = 'NotAvailableYetError';
}
/** 503: maintenance, not ready, or the model is not available right now. */
export class ServiceUnavailableError extends InternalServerError {
  override name = 'ServiceUnavailableError';
}

/** The server could not be reached, or the connection broke. */
export class APIConnectionError extends ManthanError {
  override name = 'APIConnectionError';
  constructor(message: string, options?: { cause?: unknown }) {
    super(message, options);
  }
}
/** The request (or, for a stream, the wait for the next bytes) took longer than `timeout`. */
export class APITimeoutError extends APIConnectionError {
  override name = 'APITimeoutError';
}

/** The error class for a status and code. */
function classFor(status: number, code: string | null): typeof APIError {
  if (status === 403 && code === 'feature_disabled') return FeatureDisabledError;
  if (status === 501) return NotAvailableYetError;
  if (status === 503) return ServiceUnavailableError;
  if (status === 401) return AuthenticationError;
  if (status === 403) return PermissionDeniedError;
  if (status === 404) return NotFoundError;
  if (status === 409) return ConflictError;
  if (status === 422) return UnprocessableEntityError;
  if (status === 429) return RateLimitError;
  if (status >= 500) return InternalServerError;
  return status >= 400 && status < 500 ? BadRequestError : APIError;
}

function text(v: unknown): string | null {
  return typeof v === 'string' ? v : null;
}

/** Reads `{ "error": { message, type, code, param } }`, or the RFC 6749 shape. */
export function detailsOf(body: unknown, fallback: string): ErrorDetails {
  if (body && typeof body === 'object' && 'error' in body) {
    const e = (body as { error: unknown; error_description?: unknown }).error;
    if (e && typeof e === 'object') {
      const o = e as Record<string, unknown>;
      return {
        message: text(o.message) ?? fallback,
        type: text(o.type),
        code: text(o.code),
        param: text(o.param),
      };
    }
    if (typeof e === 'string') {
      const description = text((body as { error_description?: unknown }).error_description);
      return { message: description ?? e, type: null, code: e, param: null };
    }
  }
  return { message: fallback, type: null, code: null, param: null };
}

/** The error for an HTTP response. */
export function errorFromResponse(status: number, headers: Headers, raw: string): APIError {
  let body: unknown = raw;
  try {
    body = raw ? JSON.parse(raw) : null;
  } catch {
    // Not JSON (a proxy's page, for example): keep the text.
  }
  const details = detailsOf(body, `HTTP ${status}`);
  const Cls = classFor(status, details.code);
  return new Cls(status, details, { headers, body });
}

/** The error for an `{"error": …}` event inside a stream. */
export function errorFromEvent(body: unknown): APIError {
  const details = detailsOf(body, 'The stream failed.');
  const known = details.code ? (ERROR_CODES as Record<string, { status: number }>)[details.code] : undefined;
  const status = known?.status ?? 500;
  const Cls = classFor(status, details.code);
  return new Cls(status, details, { body, inStream: true });
}
