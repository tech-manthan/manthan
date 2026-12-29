// The app-server client: the handshake, typed requests, events and answers to the server's
// own requests (approvals, questions).

import { spawn, type ChildProcess } from 'node:child_process';
import { connect as netConnect } from 'node:net';

import { ConnectionClosed, RpcError } from './errors.ts';
import {
  ERROR_CODES,
  PROTOCOL_VERSION,
  type ApprovalRequestParams,
  type ApprovalRequestResult,
  type ClientCapabilities,
  type ClientRequests,
  type EventEnvelope,
  type InitializeResult,
  type InputRequestParams,
  type InputRequestResult,
  type PeerInfo,
  type RequestId,
  type ThreadId,
  type ThreadOpened,
  type ThreadStartParams,
  type TurnStatus,
  type UserInput,
} from './generated.ts';
import { lineTransport, parseMessage, type Message, type Transport } from './jsonrpc.ts';

/** Answers an approval; `signal` aborts when the server withdraws the request. */
export type ApprovalHandler = (
  params: ApprovalRequestParams,
  signal: AbortSignal,
) => Promise<ApprovalRequestResult> | ApprovalRequestResult;

/** Answers a question for the user; `signal` aborts when the server withdraws it. */
export type InputHandler = (
  params: InputRequestParams,
  signal: AbortSignal,
) => Promise<InputRequestResult> | InputRequestResult;

/** How the client introduces itself and what it handles. */
export interface ClientOptions {
  /** Sent in `initialize` (default: `manthan-agent` + the package version). */
  clientInfo?: PeerInfo;
  /** Answers `approval/request`. Without it approvals arrive only as events. */
  onApproval?: ApprovalHandler;
  /** Answers `input/request`. Without it questions arrive only as events. */
  onInput?: InputHandler;
  /** Event types not to receive (`item_delta`, for example). */
  optOutEvents?: string[];
}

/** How to start `manthan app-server`. */
export interface SpawnOptions extends ClientOptions {
  /** The `manthan` binary (default: `manthan` on `PATH`). */
  command?: string;
  /** Extra arguments after `app-server`. */
  args?: string[];
  /** Working directory of the process. */
  cwd?: string;
  /** Environment of the process (default: this process's). */
  env?: NodeJS.ProcessEnv;
}

/** Options of one request. */
export interface RequestOptions {
  /** Aborting sends `$/cancelRequest`; the promise rejects with the abort reason. */
  signal?: AbortSignal;
}

/** The end of a turn run with {@link AgentClient.runTurn}. */
export interface TurnResult {
  /** How it ended. */
  status: TurnStatus;
  /** Every event of the thread from `turn_started` to `turn_completed`, in order. */
  events: EventEnvelope[];
}

type Pending = {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
};

type Listener = (event: EventEnvelope) => void;

/** A client of one app-server connection. */
export class AgentClient {
  readonly #transport: Transport;
  readonly #pending = new Map<RequestId, Pending>();
  readonly #answering = new Map<RequestId, AbortController>();
  readonly #listeners = new Set<Listener>();
  readonly #options: ClientOptions;
  #nextId = 0;
  #closed: Error | undefined;
  readonly #done: Promise<void>;
  #child: ChildProcess | undefined;
  /** What `initialize` answered. */
  server: InitializeResult | undefined;

  private constructor(transport: Transport, options: ClientOptions) {
    this.#transport = transport;
    this.#options = options;
    this.#done = this.#read();
  }

  /** Connects over `transport` and runs the handshake. */
  static async connect(transport: Transport, options: ClientOptions = {}): Promise<AgentClient> {
    const client = new AgentClient(transport, options);
    try {
      await client.#initialize();
    } catch (e) {
      client.#transport.close();
      throw e;
    }
    return client;
  }

  /** Starts `manthan app-server` (stdio) and connects to it. */
  static async spawn(options: SpawnOptions = {}): Promise<AgentClient> {
    const child = spawn(options.command ?? 'manthan', ['app-server', ...(options.args ?? [])], {
      cwd: options.cwd,
      env: options.env ?? process.env,
      stdio: ['pipe', 'pipe', 'inherit'],
    });
    const failed = new Promise<never>((_, reject) => {
      child.once('error', reject);
    });
    if (!child.stdin || !child.stdout) throw new Error('the app-server has no stdio');
    const connecting = AgentClient.connect(lineTransport(child.stdout, child.stdin), options);
    const client = await Promise.race([connecting, failed]);
    client.#child = child;
    return client;
  }

  /** Connects to `manthan app-server --listen unix:<path>`. */
  static async connectUnix(path: string, options: ClientOptions = {}): Promise<AgentClient> {
    const socket = netConnect(path);
    await new Promise<void>((resolve, reject) => {
      socket.once('connect', resolve);
      socket.once('error', reject);
    });
    return AgentClient.connect(lineTransport(socket, socket), options);
  }

  /** Sends a request and waits for its result. */
  request<M extends keyof ClientRequests>(
    method: M,
    params: ClientRequests[M]['params'],
    options: RequestOptions = {},
  ): Promise<ClientRequests[M]['result']> {
    if (this.#closed) return Promise.reject(this.#closed);
    const { signal } = options;
    if (signal?.aborted) return Promise.reject(signal.reason);
    this.#nextId += 1;
    const id = this.#nextId;
    return new Promise((resolve, reject) => {
      const onAbort = () => {
        if (!this.#pending.delete(id)) return;
        this.#notify('$/cancelRequest', { id });
        reject(signal?.reason);
      };
      this.#pending.set(id, {
        resolve: (v) => {
          signal?.removeEventListener('abort', onAbort);
          resolve(v as ClientRequests[M]['result']);
        },
        reject: (e) => {
          signal?.removeEventListener('abort', onAbort);
          reject(e);
        },
      });
      signal?.addEventListener('abort', onAbort, { once: true });
      this.#send({ jsonrpc: '2.0', id, method, params });
    });
  }

  /** Calls `listener` for every event of every thread on this connection; returns a function that stops it. */
  onEvent(listener: Listener): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /**
   * The events of `threadId` (or of every thread) from now on, as an async iterator; it ends
   * when the connection closes or the loop breaks.
   */
  events(threadId?: ThreadId): AsyncIterableIterator<EventEnvelope> {
    const queue: EventEnvelope[] = [];
    let wake: (() => void) | undefined;
    let ended = false;
    const stop = this.onEvent((e) => {
      if (threadId === undefined || e.thread_id === threadId) {
        queue.push(e);
        wake?.();
      }
    });
    const end = () => {
      ended = true;
      stop();
      wake?.();
    };
    void this.#done.then(end, end);
    const iterator: AsyncIterableIterator<EventEnvelope> = {
      next: async () => {
        for (;;) {
          const e = queue.shift();
          if (e) return { value: e, done: false };
          if (ended) return { value: undefined, done: true };
          await new Promise<void>((r) => {
            wake = r;
          });
          wake = undefined;
        }
      },
      return: async () => {
        end();
        return { value: undefined, done: true };
      },
      [Symbol.asyncIterator]() {
        return iterator;
      },
    };
    return iterator;
  }

  /** `thread/start`. */
  startThread(params: ThreadStartParams): Promise<ThreadOpened> {
    return this.request('thread/start', params);
  }

  /**
   * Starts a turn and waits for it to end, collecting its events. Approvals and questions go
   * to the handlers given in the options.
   */
  async runTurn(threadId: ThreadId, input: string | UserInput, options: RequestOptions = {}): Promise<TurnResult> {
    const content: UserInput = typeof input === 'string' ? { content: [{ type: 'text', text: input }] } : input;
    const events: EventEnvelope[] = [];
    const stream = this.events(threadId);
    const interrupt = () => {
      void this.request('turn/interrupt', { thread_id: threadId }).catch(() => undefined);
    };
    options.signal?.addEventListener('abort', interrupt, { once: true });
    try {
      await this.request('turn/start', { thread_id: threadId, input: content });
      for await (const e of stream) {
        // Events queued before this turn (a new thread's `thread_started`) are not part of it.
        if (events.length === 0 && e.event.type !== 'turn_started') continue;
        events.push(e);
        if (e.event.type === 'turn_completed') return { status: e.event.status, events };
      }
      throw this.#closed ?? new ConnectionClosed();
    } finally {
      options.signal?.removeEventListener('abort', interrupt);
      await stream.return?.();
    }
  }

  /** Sends `shutdown`, closes the connection and waits for a spawned server to exit. */
  async close(): Promise<void> {
    if (!this.#closed) {
      try {
        await this.request('shutdown', {});
      } catch {
        // Already closing: nothing to wait for.
      }
      this.#transport.close();
    }
    await this.#done;
    const child = this.#child;
    if (child && child.exitCode === null && child.signalCode === null) {
      await new Promise<void>((resolve) => child.once('exit', () => resolve()));
    }
  }

  /** Resolves when the connection has closed. */
  get closed(): Promise<void> {
    return this.#done;
  }

  async #initialize(): Promise<void> {
    const capabilities: ClientCapabilities = {
      approvals: this.#options.onApproval !== undefined,
      input_requests: this.#options.onInput !== undefined,
    };
    if (this.#options.optOutEvents?.length) capabilities.opt_out_events = this.#options.optOutEvents;
    this.server = await this.request('initialize', {
      client_info: this.#options.clientInfo ?? { name: 'manthan-agent', version: '0.0.0' },
      protocol_version: PROTOCOL_VERSION,
      capabilities,
    });
    this.#notify('initialized', {});
  }

  #send(message: Message): void {
    if (this.#closed) return;
    try {
      this.#transport.send(JSON.stringify(message));
    } catch (e) {
      this.#shut(e instanceof Error ? e : new ConnectionClosed(String(e)));
    }
  }

  #notify(method: string, params: unknown): void {
    this.#send({ jsonrpc: '2.0', method, params });
  }

  #reply(id: RequestId, result: unknown): void {
    this.#send({ jsonrpc: '2.0', id, result });
  }

  #replyError(id: RequestId, code: number, message: string): void {
    this.#send({ jsonrpc: '2.0', id, error: { code, message } });
  }

  async #read(): Promise<void> {
    try {
      for await (const text of this.#transport.messages()) {
        const message = parseMessage(text);
        if (message) this.#dispatch(message);
      }
      this.#shut(new ConnectionClosed());
    } catch (e) {
      this.#shut(e instanceof Error ? e : new ConnectionClosed(String(e)));
    }
  }

  #shut(error: Error): void {
    if (this.#closed) return;
    this.#closed = error;
    for (const pending of this.#pending.values()) pending.reject(error);
    this.#pending.clear();
    for (const controller of this.#answering.values()) controller.abort(error);
    this.#answering.clear();
  }

  #dispatch(m: Message): void {
    if (m.method === undefined) {
      // A response or an error to one of our requests.
      if (m.id === undefined || m.id === null) return;
      const pending = this.#pending.get(m.id);
      if (!pending) return;
      this.#pending.delete(m.id);
      if (m.error) pending.reject(new RpcError(m.error));
      else pending.resolve(m.result);
      return;
    }
    if (m.id === undefined || m.id === null) {
      this.#onNotification(m.method, m.params);
      return;
    }
    void this.#onRequest(m.id, m.method, m.params);
  }

  #onNotification(method: string, params: unknown): void {
    if (method === 'thread/event') {
      const envelope = params as EventEnvelope;
      for (const listener of [...this.#listeners]) {
        try {
          listener(envelope);
        } catch {
          // A listener's own failure must not stop the others.
        }
      }
    } else if (method === '$/cancelRequest') {
      const id = (params as { id?: RequestId } | undefined)?.id;
      if (id === undefined) return;
      const controller = this.#answering.get(id);
      if (controller) {
        this.#answering.delete(id);
        controller.abort(new Error('the server withdrew the request'));
      }
    }
  }

  async #onRequest(id: RequestId, method: string, params: unknown): Promise<void> {
    const handler =
      method === 'approval/request'
        ? (this.#options.onApproval as ((p: unknown, s: AbortSignal) => unknown) | undefined)
        : method === 'input/request'
          ? (this.#options.onInput as ((p: unknown, s: AbortSignal) => unknown) | undefined)
          : undefined;
    if (!handler) {
      this.#replyError(id, ERROR_CODES.method_not_found, `this client does not handle ${method}`);
      return;
    }
    const controller = new AbortController();
    this.#answering.set(id, controller);
    try {
      const result = await handler(params, controller.signal);
      if (!controller.signal.aborted) this.#reply(id, result);
    } catch (e) {
      if (!controller.signal.aborted) {
        this.#replyError(id, ERROR_CODES.internal_error, e instanceof Error ? e.message : String(e));
      }
    } finally {
      this.#answering.delete(id);
    }
  }
}
