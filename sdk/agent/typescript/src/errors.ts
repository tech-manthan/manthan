// Errors the client raises.

import { ERROR_CODES, type ErrorCodeName } from './generated.ts';
import type { ErrorObject } from './jsonrpc.ts';

/** The server answered a request with an error. */
export class RpcError extends Error {
  /** The JSON-RPC error code. */
  readonly code: number;
  /** Extra data (`{"path": ...}` for bad params, `{"agent_code": ...}` for agent errors). */
  readonly data: unknown;

  constructor(error: ErrorObject) {
    super(error.message);
    this.name = 'RpcError';
    this.code = error.code;
    this.data = error.data;
  }

  /** The code's name (`thread_not_found`, ...), or `undefined` for a code this version does not know. */
  get codeName(): ErrorCodeName | undefined {
    const entry = Object.entries(ERROR_CODES).find(([, code]) => code === this.code);
    return entry?.[0] as ErrorCodeName | undefined;
  }
}

/** The connection closed before the answer came. */
export class ConnectionClosed extends Error {
  constructor(message = 'the app-server connection closed') {
    super(message);
    this.name = 'ConnectionClosed';
  }
}
