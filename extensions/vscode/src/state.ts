// The chat as the panel shows it, built from the thread's events. Pure: no VS Code, no I/O,
// so every event kind is covered by unit tests.

import type {
  ApprovalDecision,
  Checkpoint,
  ApprovalRequest,
  ContextUsage,
  EventEnvelope,
  InputRequest,
  Item,
  ItemDelta,
  ModelRef,
  PermissionMode,
  Thread,
  TodoItem,
  UserContent,
} from './protocol.ts';

/** One entry of the transcript. */
export type Entry =
  | { kind: 'user'; id: string; text: string; mentions: string[] }
  | { kind: 'assistant'; id: string; text: string; streaming: boolean }
  | { kind: 'reasoning'; id: string; text: string; streaming: boolean }
  | {
      kind: 'tool';
      id: string;
      callId: string;
      tool: string;
      /** One line: the command, the path, or the tool's input shortened. */
      summary: string;
      /** Output so far (live for commands), then the result. */
      output: string;
      isError: boolean;
      running: boolean;
      durationMs?: number;
    }
  | { kind: 'approval'; id: string; approvalId: string; summary: string; tool: string; decision?: string }
  | { kind: 'error'; id: string; message: string }
  | { kind: 'notice'; id: string; text: string; tone: 'info' | 'warn' }
  | { kind: 'summary'; id: string; text: string };

/** A piece of editor context waiting to go out with the next message. */
export interface Attachment {
  id: string;
  kind: 'selection' | 'file' | 'diagnostics' | 'terminal';
  /** Chip label, e.g. `src/main.rs:10-20`. */
  label: string;
  /** For `file`: the path sent as a mention. Otherwise the text sent. */
  value: string;
}

/** A file the agent changed (or wants to change) in this conversation. */
export interface ChangedFile {
  path: string;
  /** `pending`: waiting for approval; `applied`: written; `rejected`: refused or reverted. */
  status: 'pending' | 'applied' | 'rejected';
}

/** Connection to the app-server. */
export type ConnectionState = 'starting' | 'ready' | 'failed' | 'stopped';

/** Token counts for the status bar and the panel header. */
export interface UsageView {
  context?: ContextUsage;
  /** Input + output tokens of every turn of this conversation. */
  totalTokens: number;
  /** Of the running (or last) turn. */
  turnTokens: number;
}

/** Everything the panel renders. */
export interface ViewState {
  connection: ConnectionState;
  /** Why the connection failed or stopped, in words for people. */
  problem?: string;
  thread?: { id: string; title?: string; mode: PermissionMode; model: string; cwd: string };
  entries: Entry[];
  running: boolean;
  todos: TodoItem[];
  usage: UsageView;
  approvals: ApprovalRequest[];
  questions: InputRequest[];
  attachments: Attachment[];
  changes: ChangedFile[];
  /** Checkpoints taken after turns that changed files, oldest first (for undo). */
  checkpoints: Checkpoint[];
}

/** `provider/model`. */
export function modelLabel(model: ModelRef | undefined | null): string {
  if (!model) return '';
  return `${model.provider}/${model.model}`;
}

/** Parses `provider/model` (the model id may contain `/`); undefined when either part is empty. */
export function parseModel(text: string): ModelRef | undefined {
  const t = text.trim();
  const slash = t.indexOf('/');
  if (slash <= 0 || slash === t.length - 1) return undefined;
  return { provider: t.slice(0, slash), model: t.slice(slash + 1) };
}

function oneLine(text: string, max = 120): string {
  const line = text.replace(/\s+/g, ' ').trim();
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
}

/** A one-line description of a tool call from its input. */
export function toolSummary(tool: string, input: unknown): string {
  if (typeof input === 'object' && input !== null && !Array.isArray(input)) {
    const o = input as Record<string, unknown>;
    for (const key of ['command', 'path', 'file_path', 'pattern', 'url', 'query', 'description']) {
      const v = o[key];
      if (typeof v === 'string' && v !== '') return oneLine(v);
    }
    return oneLine(JSON.stringify(input));
  }
  if (typeof input === 'string') return oneLine(input);
  return tool;
}

/** Text of a user message: text parts as they are, mentions as `@path`. */
export function userText(content: UserContent[]): { text: string; mentions: string[] } {
  const mentions: string[] = [];
  const parts: string[] = [];
  for (const c of content) {
    if (c.type === 'text') parts.push(c.text);
    else if (c.type === 'mention') {
      mentions.push(c.path);
      parts.push(`@${c.path}`);
    } else if (c.type === 'image') parts.push('[image]');
  }
  return { text: parts.join(' ').trim(), mentions };
}

/** How a decision reads in the transcript. */
export function decisionLabel(decision: ApprovalDecision): string {
  switch (decision.type) {
    case 'allow_once':
      return 'allowed once';
    case 'allow_session':
      return `allowed for this session (${decision.rule})`;
    case 'allow_always':
      return `always allowed (${decision.rule})`;
    case 'edit_then_allow':
      return 'allowed after changes';
    case 'deny':
      return decision.note ? `denied: ${decision.note}` : 'denied';
    default:
      return 'answered';
  }
}

const EDIT_TOOLS = new Set(['write', 'edit', 'notebook_edit']);

/** `path` resolved against `cwd` unless it is absolute already (POSIX or Windows). */
export function absolute(path: string, cwd: string | undefined): string {
  if (!cwd || path.startsWith('/') || /^[A-Za-z]:[\\/]/.test(path) || path.startsWith('\\\\')) return path;
  const sep = cwd.includes('\\') && !cwd.includes('/') ? '\\' : '/';
  const rel = path.startsWith('./') || path.startsWith('.\\') ? path.slice(2) : path;
  return cwd.endsWith(sep) ? cwd + rel : cwd + sep + rel;
}

function pathOf(input: unknown): string | undefined {
  if (typeof input !== 'object' || input === null) return undefined;
  const o = input as Record<string, unknown>;
  const p = o.path ?? o.file_path ?? o.notebook_path;
  return typeof p === 'string' ? p : undefined;
}

/**
 * The chat model of one conversation. `apply` takes every `thread/event` of the thread;
 * the other methods are the extension's own changes (attachments, connection).
 */
export class ChatModel {
  #state: ViewState = ChatModel.empty();
  #lastSeq = -1;
  /** Tool-result item id → tool-call id (live output arrives on the result item). */
  #resultToCall = new Map<string, string>();
  #nextLocal = 0;

  static empty(): ViewState {
    return {
      connection: 'starting',
      entries: [],
      running: false,
      todos: [],
      usage: { totalTokens: 0, turnTokens: 0 },
      approvals: [],
      questions: [],
      attachments: [],
      changes: [],
      checkpoints: [],
    };
  }

  /** The current state (the same object until the next change; do not mutate it). */
  get state(): ViewState {
    return this.#state;
  }

  /** Drops the conversation, keeping the connection state and the attachments. */
  reset(): void {
    const { connection, problem, attachments } = this.#state;
    this.#state = { ...ChatModel.empty(), connection, problem, attachments };
    this.#lastSeq = -1;
    this.#resultToCall.clear();
    this.#callPaths.clear();
  }

  setConnection(connection: ConnectionState, problem?: string): void {
    this.#state.connection = connection;
    this.#state.problem = problem;
    if (connection !== 'ready') {
      this.#state.running = false;
      this.#state.approvals = [];
      this.#state.questions = [];
      for (const e of this.#state.entries) {
        if ((e.kind === 'assistant' || e.kind === 'reasoning') && e.streaming) e.streaming = false;
        if (e.kind === 'tool' && e.running) e.running = false;
      }
    }
  }

  addAttachment(a: Omit<Attachment, 'id'>): Attachment {
    // The same file or the same selection twice is one chip.
    const same = this.#state.attachments.find((x) => x.kind === a.kind && x.label === a.label && x.value === a.value);
    if (same) return same;
    const attachment = { ...a, id: this.#local('att') };
    this.#state.attachments.push(attachment);
    return attachment;
  }

  removeAttachment(id: string): void {
    this.#state.attachments = this.#state.attachments.filter((a) => a.id !== id);
  }

  /** Takes the attachments for sending (they leave the composer). */
  takeAttachments(): Attachment[] {
    const out = this.#state.attachments;
    this.#state.attachments = [];
    return out;
  }

  /** A line from the extension itself (not from the agent). */
  notice(text: string, tone: 'info' | 'warn' = 'info'): void {
    this.#state.entries.push({ kind: 'notice', id: this.#local('note'), text, tone });
  }

  /** Marks a changed file's review outcome (accepted files are `applied` once the tool ran). */
  setChange(path: string, status: ChangedFile['status']): void {
    const found = this.#state.changes.find((c) => c.path === path);
    if (found) found.status = status;
    else this.#state.changes.push({ path, status });
  }

  /** A server request for an approval, answered by the extension; the event may also come. */
  approvalAsked(request: ApprovalRequest): void {
    this.#addApproval(request);
  }

  /** The extension answered (or the server withdrew) an approval. */
  approvalDone(approvalId: string, decision?: ApprovalDecision): void {
    this.#state.approvals = this.#state.approvals.filter((a) => a.approval_id !== approvalId);
    const entry = this.#state.entries.find((e) => e.kind === 'approval' && e.approvalId === approvalId);
    if (entry && entry.kind === 'approval' && decision && !entry.decision) entry.decision = decisionLabel(decision);
  }

  questionAsked(request: InputRequest): void {
    if (!this.#state.questions.some((q) => q.id === request.id)) this.#state.questions.push(request);
  }

  questionDone(id: string): void {
    this.#state.questions = this.#state.questions.filter((q) => q.id !== id);
  }

  /** Applies one event. Returns false when it was ignored (another thread, or seen before). */
  apply(envelope: EventEnvelope): boolean {
    const thread = this.#state.thread;
    const event = envelope.event;
    if (event.type === 'thread_started') {
      // Only the open thread's own start counts (a subagent's thread, or a thread closed a
      // moment ago, is not the conversation shown).
      if (thread && thread.id !== event.thread.id) return false;
      if (envelope.seq <= this.#lastSeq) return false;
      this.#setThread(event.thread);
      this.#lastSeq = envelope.seq;
      return true;
    }
    if (!thread || envelope.thread_id !== thread.id) return false;
    if (envelope.seq <= this.#lastSeq) return false;
    this.#lastSeq = envelope.seq;
    this.#handle(envelope);
    return true;
  }

  /** Opens a conversation: the transcript starts empty (see {@link replay} for a resumed one). */
  open(thread: Thread): void {
    this.reset();
    this.#setThread(thread);
  }

  /** Applies a stored event of the open thread (a resumed transcript), without the order check. */
  replay(envelope: EventEnvelope): void {
    if (envelope.thread_id !== this.#state.thread?.id) return;
    this.#handle(envelope);
  }

  #handle(envelope: EventEnvelope): void {
    const event = envelope.event;
    const s = this.#state;
    const thread = s.thread;
    if (!thread) return;
    switch (event.type) {
      case 'turn_started':
        s.running = true;
        s.usage.turnTokens = 0;
        s.thread = { ...thread, model: modelLabel(event.model) };
        break;
      case 'item_started':
        this.#itemStarted(event.item);
        break;
      case 'item_delta':
        this.#delta(event.item_id, event.delta);
        break;
      case 'item_completed':
        this.#itemCompleted(event.item);
        break;
      case 'approval_requested':
        this.#addApproval(event.request);
        break;
      case 'todos_updated':
        s.todos = event.todos;
        break;
      case 'token_usage':
        s.usage.context = event.context;
        s.usage.turnTokens = event.turn_total.input_tokens + event.turn_total.output_tokens;
        break;
      case 'compacted':
        this.notice(`Context compacted: ${event.tokens_before} to ${event.tokens_after} tokens.`);
        break;
      case 'mode_changed':
        s.thread = { ...thread, mode: event.mode };
        break;
      case 'model_changed':
        s.thread = { ...thread, model: modelLabel(event.model) };
        break;
      case 'title_changed':
        s.thread = { ...thread, title: event.title };
        break;
      case 'warning':
        this.notice(event.message, 'warn');
        break;
      case 'hook_completed':
        if (event.status !== 'succeeded') {
          this.notice(`Hook ${event.name} (${event.event}) ${event.status.replace('_', ' ')}${event.message ? `: ${event.message}` : ''}`, 'warn');
        }
        break;
      case 'checkpoint_created':
        s.checkpoints.push(event.checkpoint);
        break;
      case 'rewound': {
        const at = s.checkpoints.findIndex((c) => c.id === event.checkpoint_id);
        if (at >= 0) s.checkpoints = s.checkpoints.slice(0, event.before ? at : at + 1);
        this.notice(`Restored ${event.scope === 'both' ? 'files and conversation' : event.scope} to a checkpoint.`);
        break;
      }
      case 'input_requested':
        this.questionAsked(event.request);
        break;
      case 'input_resolved':
        this.questionDone(event.request_id);
        break;
      case 'subagent_started':
        this.notice(`Subagent ${event.subagent.agent} started.`);
        break;
      case 'subagent_completed':
        this.notice(`Subagent ${event.status === 'completed' ? 'finished' : event.status}: ${oneLine(event.summary, 200)}`);
        break;
      case 'turn_completed':
        s.running = false;
        s.usage.totalTokens += event.usage.input_tokens + event.usage.output_tokens;
        s.usage.turnTokens = event.usage.input_tokens + event.usage.output_tokens;
        s.approvals = s.approvals.filter((a) => a.turn_id !== event.turn_id);
        s.questions = s.questions.filter((q) => q.turn_id !== event.turn_id);
        for (const e of s.entries) {
          if ((e.kind === 'assistant' || e.kind === 'reasoning') && e.streaming) e.streaming = false;
          if (e.kind === 'tool' && e.running) e.running = false;
        }
        if (event.status === 'failed') {
          s.entries.push({ kind: 'error', id: this.#local('err'), message: event.error?.message ?? 'The turn failed.' });
        } else if (event.status === 'interrupted') {
          this.notice('Stopped.');
        }
        break;
      default:
        // Kinds this version does not know (later minor versions add some): ignored.
        break;
    }
  }

  #setThread(t: Thread): void {
    this.#state.thread = {
      id: t.id,
      title: t.title ?? undefined,
      mode: t.mode,
      model: modelLabel(t.model),
      cwd: t.cwd,
    };
  }

  #local(prefix: string): string {
    this.#nextLocal += 1;
    return `${prefix}-${this.#nextLocal}`;
  }

  #find<K extends Entry['kind']>(id: string, kind: K): Extract<Entry, { kind: K }> | undefined {
    const e = this.#state.entries.find((x) => x.id === id && x.kind === kind);
    return e as Extract<Entry, { kind: K }> | undefined;
  }

  #tool(callId: string): Extract<Entry, { kind: 'tool' }> | undefined {
    const e = this.#state.entries.find((x) => x.kind === 'tool' && x.callId === callId);
    return e as Extract<Entry, { kind: 'tool' }> | undefined;
  }

  #addApproval(request: ApprovalRequest): void {
    const s = this.#state;
    if (!s.approvals.some((a) => a.approval_id === request.approval_id)) s.approvals.push(request);
    const detail = request.prompt.detail;
    if (detail.type === 'file_change') {
      this.#callPaths.set(request.call_id, detail.path);
      this.setChange(detail.path, 'pending');
    }
  }

  #itemStarted(item: Item): void {
    const s = this.#state;
    switch (item.type) {
      case 'user_message': {
        const { text, mentions } = userText(item.content);
        if (!this.#find(item.id, 'user')) s.entries.push({ kind: 'user', id: item.id, text, mentions });
        break;
      }
      case 'assistant_text':
        if (!this.#find(item.id, 'assistant')) s.entries.push({ kind: 'assistant', id: item.id, text: item.text, streaming: true });
        break;
      case 'reasoning':
        if (!this.#find(item.id, 'reasoning')) s.entries.push({ kind: 'reasoning', id: item.id, text: item.text, streaming: true });
        break;
      case 'tool_call':
        if (!this.#tool(item.call_id)) {
          s.entries.push({
            kind: 'tool',
            id: item.id,
            callId: item.call_id,
            tool: item.tool,
            summary: toolSummary(item.tool, item.input),
            output: '',
            isError: false,
            running: true,
          });
        }
        break;
      case 'tool_result':
        this.#resultToCall.set(item.id, item.call_id);
        break;
      default:
        this.#itemCompleted(item);
    }
  }

  #delta(itemId: string, delta: ItemDelta): void {
    switch (delta.type) {
      case 'text': {
        const e = this.#find(itemId, 'assistant');
        if (e) e.text += delta.text;
        else this.#state.entries.push({ kind: 'assistant', id: itemId, text: delta.text, streaming: true });
        break;
      }
      case 'reasoning': {
        const e = this.#find(itemId, 'reasoning');
        if (e) e.text += delta.text;
        else this.#state.entries.push({ kind: 'reasoning', id: itemId, text: delta.text, streaming: true });
        break;
      }
      case 'tool_output': {
        const callId = this.#resultToCall.get(itemId);
        const e = callId ? this.#tool(callId) : this.#find(itemId, 'tool');
        if (e) e.output += delta.text;
        break;
      }
      default:
        // tool_input fragments: the summary is set when the call completes.
        break;
    }
  }

  #itemCompleted(item: Item): void {
    const s = this.#state;
    switch (item.type) {
      case 'user_message': {
        const { text, mentions } = userText(item.content);
        const e = this.#find(item.id, 'user');
        if (e) {
          e.text = text;
          e.mentions = mentions;
        } else s.entries.push({ kind: 'user', id: item.id, text, mentions });
        break;
      }
      case 'assistant_text': {
        const e = this.#find(item.id, 'assistant');
        if (e) {
          e.text = item.text;
          e.streaming = false;
        } else s.entries.push({ kind: 'assistant', id: item.id, text: item.text, streaming: false });
        break;
      }
      case 'reasoning': {
        const e = this.#find(item.id, 'reasoning');
        if (e) {
          e.text = item.text;
          e.streaming = false;
        } else s.entries.push({ kind: 'reasoning', id: item.id, text: item.text, streaming: false });
        break;
      }
      case 'tool_call': {
        const e = this.#tool(item.call_id);
        const summary = toolSummary(item.tool, item.input);
        if (EDIT_TOOLS.has(item.tool) && !this.#callPaths.has(item.call_id)) {
          const p = pathOf(item.input);
          if (p) this.#callPaths.set(item.call_id, absolute(p, this.#state.thread?.cwd));
        }
        if (e) {
          e.summary = summary;
          e.tool = item.tool;
        } else {
          s.entries.push({ kind: 'tool', id: item.id, callId: item.call_id, tool: item.tool, summary, output: '', isError: false, running: true });
        }
        break;
      }
      case 'tool_result': {
        this.#resultToCall.set(item.id, item.call_id);
        const e = this.#tool(item.call_id);
        if (e) {
          e.output = item.output.content;
          e.isError = item.output.is_error ?? false;
          e.running = false;
          e.durationMs = item.duration_ms;
          if (EDIT_TOOLS.has(e.tool)) this.#editFinished(item.call_id, !e.isError);
        }
        break;
      }
      case 'approval_request':
        if (!s.entries.some((e) => e.kind === 'approval' && e.approvalId === item.approval_id)) {
          s.entries.push({ kind: 'approval', id: item.id, approvalId: item.approval_id, summary: item.prompt.summary, tool: item.prompt.tool });
        }
        break;
      case 'approval_decision': {
        const e = s.entries.find((x) => x.kind === 'approval' && x.approvalId === item.approval_id);
        if (e && e.kind === 'approval') e.decision = decisionLabel(item.decision);
        s.approvals = s.approvals.filter((a) => a.approval_id !== item.approval_id);
        if (item.decision.type === 'deny') {
          const path = this.#callPaths.get(item.call_id);
          if (path) this.setChange(path, 'rejected');
        }
        break;
      }
      case 'error':
        if (!s.entries.some((e) => e.id === item.id)) s.entries.push({ kind: 'error', id: item.id, message: item.error.message });
        break;
      case 'context_summary':
        if (!s.entries.some((e) => e.id === item.id)) s.entries.push({ kind: 'summary', id: item.id, text: item.text });
        break;
      default:
        break;
    }
  }

  /** Edit tool call id → the absolute path it changes (from its approval or its input). */
  #callPaths = new Map<string, string>();

  #editFinished(callId: string, ok: boolean): void {
    const path = this.#callPaths.get(callId);
    if (!path) return;
    const known = this.#state.changes.find((c) => c.path === path);
    if (ok) this.setChange(path, 'applied');
    else if (known?.status === 'pending') this.setChange(path, 'rejected');
  }
}
