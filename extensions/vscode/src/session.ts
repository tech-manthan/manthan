// One connection to `manthan app-server` and the conversation open on it. No VS Code here: the
// editor side passes in how to start the process and how to ask the user, so the unit tests
// drive this against a fake server over in-memory streams.

import { spawn } from 'node:child_process';

import { buildInput } from './context.ts';
import {
  AgentClient,
  lineTransport,
  RpcError,
  type ApprovalDecision,
  type ApprovalRequest,
  type InputRequest,
  type InputResponse,
  type Op,
  type PeerInfo,
  type PermissionMode,
  type Thread,
  type Transport,
} from './protocol.ts';
import { ChatModel, parseModel } from './state.ts';

/** A started server: its message stream and how to stop it. */
export interface Launched {
  transport: Transport;
  /** Resolves when the process has exited, with the last lines it wrote to stderr. */
  exited: Promise<{ code: number | null; signal: string | null; stderr: string }>;
  /** Kills the process (after `shutdown` was sent or when it does not answer). */
  kill(): void;
}

/** How the session asks the user and reports. */
export interface SessionHooks {
  /** Asks the user to approve; `signal` aborts when the server withdraws the request. */
  approve(request: ApprovalRequest, signal: AbortSignal): Promise<ApprovalDecision>;
  /** Asks the user a question. */
  answer(request: InputRequest, signal: AbortSignal): Promise<InputResponse>;
  /** The chat model changed. */
  changed(): void;
  /** A line for the log. */
  log(line: string): void;
  /** Whether a path (as typed after `@`, relative to the workspace) is a file or folder. */
  isFile(path: string): Promise<boolean>;
}

/** What new conversations start with. */
export interface SessionOptions {
  cwd: string;
  /** `provider/model`, or empty for the config's model. */
  model: string;
  mode: PermissionMode;
  clientInfo: PeerInfo;
}

/** Starts `command app-server ...args` with stdio pipes. */
export function spawnServer(command: string, args: string[], options: { cwd: string; env: NodeJS.ProcessEnv }): Launched {
  const child = spawn(command, ['app-server', ...args], {
    cwd: options.cwd,
    env: options.env,
    stdio: ['pipe', 'pipe', 'pipe'],
    windowsHide: true,
  });
  let stderr = '';
  child.stderr?.setEncoding('utf8');
  child.stderr?.on('data', (chunk: string) => {
    stderr = (stderr + chunk).slice(-8000);
  });
  const exited = new Promise<{ code: number | null; signal: string | null; stderr: string }>((resolve) => {
    child.once('error', (e) => resolve({ code: null, signal: null, stderr: `${stderr}${e.message}` }));
    child.once('exit', (code, signal) => {
      // Let the last stderr chunk arrive.
      setImmediate(() => resolve({ code, signal, stderr }));
    });
  });
  if (!child.stdin || !child.stdout) throw new Error('the app-server has no stdio');
  // A write after the process died must not crash the extension host.
  child.stdin.on('error', () => undefined);
  return {
    transport: lineTransport(child.stdout, child.stdin),
    exited,
    kill: () => {
      if (child.exitCode === null && child.signalCode === null) child.kill();
    },
  };
}

/** Wraps a transport so every message is also written to the log. */
export function tracing(transport: Transport, log: (line: string) => void): Transport {
  return {
    send(text) {
      log(`--> ${text}`);
      transport.send(text);
    },
    async *messages() {
      for await (const m of transport.messages()) {
        log(`<-- ${m}`);
        yield m;
      }
    },
    close() {
      transport.close();
    },
  };
}

/** The last meaningful line of the server's stderr, for an error message. */
export function lastLine(stderr: string): string | undefined {
  const lines = stderr
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean);
  return lines[lines.length - 1];
}

/** A message for people from any failure. */
export function describeError(e: unknown): string {
  if (e instanceof RpcError) {
    const code = e.codeName ? ` (${e.codeName})` : '';
    return `${e.message}${code}`;
  }
  if (e instanceof Error) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') {
      return 'The manthan binary was not found. Set manthan.binaryPath, or install manthan on PATH.';
    }
    return e.message;
  }
  return String(e);
}

/** The agent connection plus the open conversation. */
export class AgentSession {
  readonly model = new ChatModel();
  #client: AgentClient | undefined;
  #launched: Launched | undefined;
  #stopping = false;
  readonly #hooks: SessionHooks;
  readonly #launch: () => Launched | Promise<Launched>;
  #options: SessionOptions;

  constructor(hooks: SessionHooks, launch: () => Launched | Promise<Launched>, options: SessionOptions) {
    this.#hooks = hooks;
    this.#launch = launch;
    this.#options = options;
  }

  /** The thread open now. */
  get threadId(): string | undefined {
    return this.model.state.thread?.id;
  }

  /** What `initialize` answered (server version, home). */
  get server(): AgentClient['server'] {
    return this.#client?.server;
  }

  updateOptions(options: Partial<SessionOptions>): void {
    this.#options = { ...this.#options, ...options };
  }

  /** Starts the server, runs the handshake and opens a new conversation. */
  async start(): Promise<void> {
    this.#stopping = false;
    this.model.setConnection('starting');
    this.#changed();
    let launched: Launched;
    try {
      launched = await this.#launch();
    } catch (e) {
      this.#fail(describeError(e));
      throw e;
    }
    this.#launched = launched;
    const exitInfo = launched.exited;
    try {
      const connecting = AgentClient.connect(launched.transport, {
        clientInfo: this.#options.clientInfo,
        onApproval: async ({ request }, signal) => ({ decision: await this.#approve(request, signal) }),
        onInput: async ({ request }, signal) => ({ response: await this.#answer(request, signal) }),
      });
      // A process that exits before answering (config error, app-server switched off) fails
      // the start with what it printed.
      const died = exitInfo.then((x) => {
        throw new Error(lastLine(x.stderr) ?? `the app-server exited (code ${x.code ?? x.signal})`);
      });
      this.#client = await Promise.race([connecting, died]);
    } catch (e) {
      launched.kill();
      this.#fail(describeError(e));
      throw e;
    }
    const client = this.#client;
    const info = client.server;
    if (info) this.#hooks.log(`connected to ${info.server_info.name} ${info.server_info.version} (protocol ${info.protocol_version}, home ${info.home})`);
    client.onEvent((envelope) => {
      if (this.model.apply(envelope)) this.#changed();
    });
    void client.closed.then(async () => {
      if (this.#client !== client) return;
      this.#client = undefined;
      const x = await Promise.race([exitInfo, new Promise<undefined>((r) => setTimeout(() => r(undefined), 2000))]);
      if (this.#stopping) {
        this.model.setConnection('stopped', 'The agent was stopped.');
      } else {
        const why = x ? (lastLine(x.stderr) ?? `exit code ${x.code ?? x.signal}`) : 'the connection closed';
        this.#hooks.log(`the app-server stopped: ${why}`);
        this.model.setConnection('failed', `The agent stopped: ${why}`);
      }
      this.#changed();
    });
    this.model.setConnection('ready');
    this.#changed();
    await this.newThread();
  }

  /** Opens a new conversation in the workspace folder. */
  async newThread(): Promise<Thread> {
    const client = this.#need();
    const old = this.threadId;
    const model = this.#options.model ? parseModel(this.#options.model) : undefined;
    if (this.#options.model && !model) this.#hooks.log(`ignoring manthan.model "${this.#options.model}": expected <provider>/<model>`);
    const { thread } = await client.request('thread/start', {
      cwd: this.#options.cwd,
      mode: this.#options.mode,
      model: model ?? null,
    });
    if (old) void client.request('thread/close', { thread_id: old }).catch(() => undefined);
    this.#open(thread);
    return thread;
  }

  /** The workspace's earlier conversations, newest first. */
  async listThreads(query?: string): Promise<Thread[]> {
    const { threads } = await this.#need().request('thread/list', { project_root: null, query: query || null, limit: 50 });
    return threads;
  }

  /** Reopens an earlier conversation and shows its transcript. */
  async resume(threadId: string): Promise<void> {
    const client = this.#need();
    const old = this.threadId;
    if (old === threadId) return;
    const read = await client.request('thread/read', { thread_id: threadId });
    const { thread } = await client.request('thread/resume', { thread_id: threadId, cwd: this.#options.cwd });
    if (old) void client.request('thread/close', { thread_id: old }).catch(() => undefined);
    this.#open(thread);
    // Replay the stored transcript through the model as completed items.
    let seq = -1_000_000;
    for (const turn of read.turns) {
      for (const item of turn.items) {
        seq += 1;
        this.model.replay({ thread_id: thread.id, seq, at: item.created_at, event: { type: 'item_completed', item } });
      }
    }
    this.#changed();
  }

  /** Sends a message (or steers the running turn). */
  async send(text: string): Promise<void> {
    const client = this.#need();
    const threadId = this.threadId;
    if (!threadId) throw new Error('No conversation is open.');
    const attachments = this.model.takeAttachments();
    const input = await buildInput(text, attachments, (p) => this.#hooks.isFile(p));
    if (input.content.length === 0) return;
    this.#changed();
    const method = this.model.state.running ? 'turn/steer' : 'turn/start';
    try {
      await client.request(method, { thread_id: threadId, input });
    } catch (e) {
      // Give the attachments back so the user does not lose them.
      for (const a of attachments) this.model.addAttachment(a);
      this.#changed();
      throw e;
    }
  }

  /** Stops the running turn. */
  async interrupt(): Promise<void> {
    const threadId = this.threadId;
    if (!threadId || !this.#client) return;
    await this.#client.request('turn/interrupt', { thread_id: threadId });
  }

  /** Changes the permission mode of the open conversation (and of new ones). */
  async setMode(mode: PermissionMode): Promise<void> {
    this.#options.mode = mode;
    const threadId = this.threadId;
    if (!threadId || !this.#client) return;
    await this.#client.request('thread/op', { thread_id: threadId, op: { type: 'set_mode', mode } });
  }

  /** Sends any operation to the open conversation (`compact`, `rewind`, `set_model`, ...). */
  async op(op: Op): Promise<void> {
    const threadId = this.threadId;
    if (!threadId) return;
    await this.#need().request('thread/op', { thread_id: threadId, op });
  }

  /** Sends `shutdown` and waits for the process (killing it when it does not exit in time). */
  async stop(): Promise<void> {
    this.#stopping = true;
    const client = this.#client;
    const launched = this.#launched;
    this.#launched = undefined;
    if (client) {
      const timer = setTimeout(() => launched?.kill(), 3000);
      try {
        await client.close();
      } finally {
        clearTimeout(timer);
      }
    }
    launched?.kill();
    this.model.setConnection('stopped', 'The agent was stopped.');
    this.#changed();
  }

  #open(thread: Thread): void {
    this.model.open(thread);
    this.#changed();
  }

  #need(): AgentClient {
    if (!this.#client) throw new Error('The agent is not running.');
    return this.#client;
  }

  #fail(problem: string): void {
    this.model.setConnection('failed', problem);
    this.#hooks.log(`failed: ${problem}`);
    this.#changed();
  }

  #changed(): void {
    this.#hooks.changed();
  }

  async #approve(request: ApprovalRequest, signal: AbortSignal): Promise<ApprovalDecision> {
    this.model.approvalAsked(request);
    this.#changed();
    const gone = () => {
      this.model.approvalDone(request.approval_id);
      this.#changed();
    };
    signal.addEventListener('abort', gone, { once: true });
    try {
      const decision = await this.#hooks.approve(request, signal);
      this.model.approvalDone(request.approval_id, decision);
      return decision;
    } finally {
      signal.removeEventListener('abort', gone);
      this.#changed();
    }
  }

  async #answer(request: InputRequest, signal: AbortSignal): Promise<InputResponse> {
    this.model.questionAsked(request);
    this.#changed();
    try {
      return await this.#hooks.answer(request, signal);
    } finally {
      this.model.questionDone(request.id);
      this.#changed();
    }
  }
}
