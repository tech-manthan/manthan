// A fake `manthan app-server` that speaks the protocol over in-memory streams: JSON-RPC lines
// in both directions, scripted answers, and helpers to send events and server requests.

import { PassThrough } from 'node:stream';
import { createInterface } from 'node:readline';

import { lineTransport, type EventEnvelope, type Event, type Message, type Thread } from '../../src/protocol.ts';
import type { Launched } from '../../src/session.ts';

type Handler = (params: any, message: Message) => unknown | Promise<unknown>;

/** Ids the protocol accepts (prefix + 26 base32 characters). */
export function id(prefix: string, n: number): string {
  return `${prefix}_${String(n).padStart(26, '0')}`;
}

export function thread(overrides: Partial<Thread> = {}): Thread {
  return {
    id: id('thr', 1),
    created_at: 1,
    updated_at: 1,
    cwd: '/work/demo',
    project_root: '/work/demo',
    title: null,
    model: { provider: 'local', model: 'test-model' },
    mode: 'default',
    forked_from: null,
    ...overrides,
  };
}

export class FakeServer {
  /** Every message the client sent, parsed. */
  readonly received: Message[] = [];
  readonly handlers = new Map<string, Handler>();
  readonly #toServer = new PassThrough();
  readonly #toClient = new PassThrough();
  readonly #answers = new Map<number | string, (m: Message) => void>();
  readonly #seq = new Map<string, number>();
  #nextId = 1000;
  #exit!: (x: { code: number | null; signal: string | null; stderr: string }) => void;
  readonly exited = new Promise<{ code: number | null; signal: string | null; stderr: string }>((r) => {
    this.#exit = r;
  });
  stderr = '';
  killed = false;
  /** Called after each message is handled (for tests that wait for one). */
  onMessage: ((m: Message) => void) | undefined;

  constructor() {
    this.handlers.set('initialize', () => ({ server_info: { name: 'manthan', version: 'test' }, protocol_version: '1.0', home: 'fake-home' }));
    this.handlers.set('thread/start', (p) => {
      const t = thread({ cwd: p.cwd, mode: p.mode ?? 'default', model: p.model ?? { provider: 'local', model: 'test-model' } });
      setImmediate(() => this.event(t.id, { type: 'thread_started', thread: t }));
      return { thread: t };
    });
    this.handlers.set('thread/close', () => ({}));
    this.handlers.set('turn/start', () => ({}));
    this.handlers.set('turn/steer', () => ({}));
    this.handlers.set('turn/interrupt', () => ({}));
    this.handlers.set('thread/op', () => ({}));
    this.handlers.set('shutdown', () => {
      setImmediate(() => this.close(0));
      return {};
    });
    void this.#read();
  }

  /** The launcher the session uses. */
  launched(): Launched {
    return {
      transport: lineTransport(this.#toClient, this.#toServer),
      exited: this.exited,
      kill: () => {
        this.killed = true;
        this.close(null);
      },
    };
  }

  async #read(): Promise<void> {
    const lines = createInterface({ input: this.#toServer, crlfDelay: Infinity });
    for await (const line of lines) {
      const m = JSON.parse(line) as Message;
      this.received.push(m);
      if (m.method === undefined && m.id !== undefined && m.id !== null) {
        this.#answers.get(m.id)?.(m);
        this.#answers.delete(m.id);
      } else if (m.method !== undefined && m.id !== undefined && m.id !== null) {
        const h = this.handlers.get(m.method);
        if (!h) this.#send({ jsonrpc: '2.0', id: m.id, error: { code: -32601, message: `no ${m.method}` } });
        else {
          try {
            const result = await h(m.params, m);
            this.#send({ jsonrpc: '2.0', id: m.id, result });
          } catch (e) {
            const err = e as { code?: number; message?: string; data?: unknown };
            this.#send({ jsonrpc: '2.0', id: m.id, error: { code: err.code ?? -32005, message: err.message ?? String(e), data: err.data } });
          }
        }
      }
      this.onMessage?.(m);
    }
  }

  #send(m: Message): void {
    if (!this.#toClient.writableEnded) this.#toClient.write(`${JSON.stringify(m)}\n`);
  }

  /** Sends a `thread/event` with the next seq of the thread. */
  event(threadId: string, event: Event, seq?: number): EventEnvelope {
    const next = seq ?? (this.#seq.get(threadId) ?? -1) + 1;
    this.#seq.set(threadId, Math.max(next, this.#seq.get(threadId) ?? -1));
    const envelope: EventEnvelope = { thread_id: threadId, seq: next, at: 1000 + next, event };
    this.#send({ jsonrpc: '2.0', method: 'thread/event', params: envelope });
    return envelope;
  }

  /** Sends a server request and resolves with the client's answer message. */
  request(method: string, params: unknown): { id: number; answer: Promise<Message> } {
    this.#nextId += 1;
    const rid = this.#nextId;
    const answer = new Promise<Message>((r) => this.#answers.set(rid, r));
    this.#send({ jsonrpc: '2.0', id: rid, method, params });
    return { id: rid, answer };
  }

  notify(method: string, params: unknown): void {
    this.#send({ jsonrpc: '2.0', method, params });
  }

  /** Requests of one method the client sent so far. */
  sent(method: string): Message[] {
    return this.received.filter((m) => m.method === method);
  }

  /** Waits until the client has sent a message of `method` (the n-th, from 1). */
  async waitFor(method: string, n = 1): Promise<Message> {
    for (let i = 0; i < 400; i += 1) {
      const all = this.sent(method);
      if (all.length >= n) return all[n - 1] as Message;
      await new Promise((r) => setTimeout(r, 5));
    }
    throw new Error(`the client never sent ${method} #${n}`);
  }

  /** Ends the connection as if the process exited. */
  close(code: number | null = 0): void {
    if (!this.#toClient.writableEnded) this.#toClient.end();
    this.#exit({ code, signal: null, stderr: this.stderr });
  }
}

/** Waits until `check` holds (polling), or fails after about two seconds. */
export async function until(check: () => boolean, what = 'the condition'): Promise<void> {
  for (let i = 0; i < 400; i += 1) {
    if (check()) return;
    await new Promise((r) => setTimeout(r, 5));
  }
  throw new Error(`timed out waiting for ${what}`);
}
