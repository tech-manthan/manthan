// Reads `event: conversation` server-sent events from a fetch response.
import { api } from './client';
import type { ConversationEvent } from './types';

/** Splits SSE text into events; returns the events and the unfinished rest. */
export function parseEvents(buffer: string): { events: ConversationEvent[]; rest: string } {
  const events: ConversationEvent[] = [];
  const blocks = buffer.replace(/\r\n?/g, '\n').split('\n\n');
  const rest = blocks.pop() ?? '';
  for (const block of blocks) {
    let name = 'message';
    const data: string[] = [];
    for (const line of block.split('\n')) {
      if (line.startsWith(':')) continue;
      if (line.startsWith('event:')) name = line.slice(6).trim();
      else if (line.startsWith('data:')) data.push(line.slice(5).replace(/^ /, ''));
    }
    if (name !== 'conversation' || data.length === 0) continue;
    try {
      events.push(JSON.parse(data.join('\n')) as ConversationEvent);
    } catch {
      // A broken frame is skipped; the final state comes with `done`.
    }
  }
  return { events, rest };
}

/** POSTs and calls `on` for each event until the stream ends. */
export async function streamEvents(
  path: string,
  body: unknown,
  on: (e: ConversationEvent) => void,
  signal?: AbortSignal,
): Promise<void> {
  const res = await api.raw('POST', path, { json: body, signal });
  const reader = res.body?.getReader();
  if (!reader) return;
  const decoder = new TextDecoder();
  let buffer = '';
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    buffer += decoder.decode(value, { stream: true });
    const { events, rest } = parseEvents(buffer);
    buffer = rest;
    for (const e of events) on(e);
  }
  const { events } = parseEvents(`${buffer}\n\n`);
  for (const e of events) on(e);
}
