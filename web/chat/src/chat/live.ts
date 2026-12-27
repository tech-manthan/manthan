// The answers being written, per chat, kept outside the chat page. The page that sent a message
// can be left (settings, another chat) while the answer streams; the stream goes on, and the page
// shows the answer so far again when the person comes back.
import { useSyncExternalStore } from 'react';
import type { QueryClient } from '@tanstack/react-query';
import { streamEvents } from '../lib/api/stream';
import { ApiError } from '../lib/api/client';
import { qk } from '../lib/query';
import { sawThinking } from '../lib/thinking';
import { errorText } from './Message';
import type { ConversationDetail, ConversationEvent, Part } from '../lib/api/types';

/** The answer being written: its text, tool calls and thinking so far. */
export interface Live {
  id: string;
  text: string;
  tools: Part[];
  thought: { text: string; first: number | null; last: number | null };
}

/** What a chat is doing: whether an answer runs, the answer so far, and the last error. */
export interface Run {
  busy: boolean;
  live: Live | null;
  error: string | null;
}

const IDLE: Run = { busy: false, live: null, error: null };
const runs = new Map<string, Run>();
const listeners = new Set<() => void>();

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

/** The run of a chat, now (outside React). */
export function runOf(chatId: string): Run {
  return runs.get(chatId) ?? IDLE;
}

function update(chatId: string, f: (r: Run) => Run): void {
  runs.set(chatId, f(runOf(chatId)));
  for (const l of listeners) l();
}

/** The run of a chat, for a component. */
export function useRun(chatId: string): Run {
  return useSyncExternalStore(subscribe, () => runOf(chatId));
}

export function setLive(chatId: string, f: (l: Live) => Live): void {
  update(chatId, (r) => (r.live ? { ...r, live: f(r.live) } : r));
}

export function setRunError(chatId: string, error: string | null): void {
  update(chatId, (r) => ({ ...r, error }));
}

/** Forgets every run (tests). */
export function resetRunsForTests(): void {
  runs.clear();
  for (const l of listeners) l();
}

/** Applies one stream event to the chat's run and to its cached detail. */
function onEvent(qc: QueryClient, chatId: string, e: ConversationEvent): void {
  const setDetail = (f: (d: ConversationDetail) => ConversationDetail) =>
    qc.setQueryData<ConversationDetail>(qk.chat(chatId), (d) => (d ? f(d) : d));
  if (e.type === 'message' && e.message) {
    const m = e.message;
    setDetail((d) => ({
      conversation: { ...d.conversation, current_leaf_id: m.id },
      messages: d.messages.some((x) => x.id === m.id) ? d.messages : [...d.messages, m],
    }));
    if (m.role === 'assistant' && m.status === 'streaming') {
      update(chatId, (r) => ({ ...r, live: { id: m.id, text: '', tools: [], thought: { text: '', first: null, last: null } } }));
    }
  } else if (e.type === 'delta' && e.delta) {
    const delta = e.delta;
    setLive(chatId, (l) => ({ ...l, text: l.text + delta }));
  } else if (e.type === 'reasoning' && e.delta) {
    const piece = e.delta;
    const now = Date.now();
    setLive(chatId, (l) => ({ ...l, thought: { text: l.thought.text + piece, first: l.thought.first ?? now, last: now } }));
  } else if (e.type === 'tool' && e.tool) {
    const t = e.tool;
    setLive(chatId, (l) => ({ ...l, tools: [...l.tools.filter((x) => x.id !== t.id), t] }));
  } else if (e.type === 'artifact') {
    void qc.invalidateQueries({ queryKey: qk.artifacts(chatId) });
  } else if (e.type === 'error' && e.error) {
    setRunError(chatId, errorText(e.error));
  } else if (e.type === 'done' && e.message) {
    const m = e.message;
    if (m.content.some((p) => p.type === 'reasoning')) sawThinking(m.model);
    setDetail((d) => ({ ...d, messages: d.messages.map((x) => (x.id === m.id ? m : x)) }));
    update(chatId, (r) => ({ ...r, live: null }));
  }
}

/** POSTs to `path` and streams the answer into the chat's run until it ends. */
export async function startRun(qc: QueryClient, chatId: string, path: string, body: unknown): Promise<void> {
  update(chatId, () => ({ busy: true, live: null, error: null }));
  try {
    await streamEvents(path, body, (e) => onEvent(qc, chatId, e));
  } catch (e) {
    setRunError(chatId, e instanceof ApiError ? e.message : 'The connection was lost. The answer may still finish; reload to see it.');
  } finally {
    update(chatId, (r) => ({ ...r, busy: false, live: null }));
    void qc.invalidateQueries({ queryKey: qk.chat(chatId) });
    void qc.invalidateQueries({ queryKey: qk.chatsAll });
    void qc.invalidateQueries({ queryKey: qk.me });
  }
}
