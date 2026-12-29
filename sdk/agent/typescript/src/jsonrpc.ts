// JSON-RPC 2.0 framing: one message per line, over any pair of streams.

import { createInterface } from 'node:readline';
import type { Readable, Writable } from 'node:stream';

import type { RequestId } from './generated.ts';

/** The error object of a JSON-RPC error response. */
export interface ErrorObject {
  code: number;
  message: string;
  data?: unknown;
}

/** Any JSON-RPC message, as parsed from a line. */
export interface Message {
  jsonrpc: '2.0';
  id?: RequestId | null;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: ErrorObject;
}

/** A way to send and receive JSON-RPC messages (one JSON text each). */
export interface Transport {
  /** Sends one message. */
  send(text: string): void;
  /** Every message received, until the other side closes. */
  messages(): AsyncIterable<string>;
  /** Closes the sending side. */
  close(): void;
}

/** A transport over a readable and a writable stream: one message per line. */
export function lineTransport(input: Readable, output: Writable): Transport {
  return {
    send(text) {
      if (text.includes('\n')) throw new Error('a message must not contain a newline');
      output.write(`${text}\n`);
    },
    async *messages() {
      const lines = createInterface({ input, crlfDelay: Infinity });
      for await (const line of lines) {
        if (line.trim() !== '') yield line;
      }
    },
    close() {
      output.end();
    },
  };
}

/** Parses one message; `undefined` when it is not a JSON-RPC 2.0 object. */
export function parseMessage(text: string): Message | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return undefined;
  const m = value as Record<string, unknown>;
  if (m.jsonrpc !== '2.0') return undefined;
  return m as unknown as Message;
}
