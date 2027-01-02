#!/usr/bin/env node
// A stand-in for `manthan app-server` in the integration tests: answers the handshake, opens
// threads, and for each message streams an answer. A message containing "edit" first asks to
// change notes.txt and waits for the answer; one containing "ask" asks a question.
import { createInterface } from 'node:readline';

if (process.argv[2] !== 'app-server') {
  console.error('the stand-in only does app-server');
  process.exit(2);
}

const send = (m) => process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', ...m })}\n`);
const pad = (n) => String(n).padStart(26, '0');
const threadId = `thr_${pad(1)}`;
let seq = -1;
let item = 0;
let serverId = 0;
const waiting = new Map();
const event = (e) => send({ method: 'thread/event', params: { thread_id: threadId, seq: ++seq, at: Date.now(), event: e } });
const ask = (method, params) =>
  new Promise((resolve) => {
    serverId += 1;
    waiting.set(serverId, resolve);
    send({ id: serverId, method, params });
  });

let cwd = process.cwd();

async function turn(text) {
  const turnId = `turn_${pad(seq + 10)}`;
  event({ type: 'turn_started', turn_id: turnId, model: { provider: 'stand-in', model: 'echo' } });
  if (text.includes('edit')) {
    const path = `${cwd}/notes.txt`;
    const request = {
      approval_id: `apr_${pad(1)}`,
      call_id: 'call_1',
      thread_id: threadId,
      turn_id: turnId,
      prompt: {
        tool: 'write',
        kind: 'edit',
        target: { type: 'paths', paths: [path], access: 'write' },
        summary: 'Edit notes.txt',
        reason: 'edits need approval in default mode',
        detail: { type: 'file_change', path, diff: '--- a/notes.txt\n+++ b/notes.txt\n@@ -1,2 +1,2 @@\n-first\n+FIRST\n second\n' },
      },
    };
    event({ type: 'approval_requested', request });
    const answer = await ask('approval/request', { request });
    event({ type: 'warning', message: `decision: ${answer.result?.decision?.type ?? 'error'}` });
  }
  if (text.includes('ask')) {
    const answer = await ask('input/request', { request: { id: `inp_${pad(1)}`, message: 'Which one?', options: ['left', 'right'], source: { type: 'ask_user', call_id: 'c2' }, turn_id: turnId } });
    event({ type: 'warning', message: `answer: ${JSON.stringify(answer.result?.response ?? null)}` });
  }
  item += 1;
  const id = `item_${pad(item)}`;
  event({ type: 'item_started', item: { id, turn_id: turnId, created_at: Date.now(), type: 'assistant_text', text: '' } });
  for (const word of `You said: ${text}`.split(' ')) event({ type: 'item_delta', item_id: id, delta: { type: 'text', text: `${word} ` } });
  event({ type: 'item_completed', item: { id, turn_id: turnId, created_at: Date.now(), type: 'assistant_text', text: `You said: ${text}` } });
  event({ type: 'token_usage', turn_id: turnId, last: { input_tokens: 10, output_tokens: 5 }, turn_total: { input_tokens: 10, output_tokens: 5 }, context: { used_tokens: 100, limit_tokens: 8192, exact: true } });
  event({ type: 'turn_completed', turn_id: turnId, status: 'completed', usage: { input_tokens: 10, output_tokens: 5 } });
}

const thread = () => ({ id: threadId, created_at: 1, updated_at: 1, cwd, project_root: cwd, title: null, model: { provider: 'stand-in', model: 'echo' }, mode: 'default', forked_from: null });

for await (const line of createInterface({ input: process.stdin })) {
  if (!line.trim()) continue;
  const m = JSON.parse(line);
  if (m.method === undefined) {
    waiting.get(m.id)?.(m);
    waiting.delete(m.id);
    continue;
  }
  if (m.id === undefined) continue;
  switch (m.method) {
    case 'initialize':
      send({ id: m.id, result: { server_info: { name: 'manthan', version: 'stand-in' }, protocol_version: '1.0', home: 'stand-in-home' } });
      break;
    case 'thread/start':
      cwd = m.params.cwd;
      send({ id: m.id, result: { thread: thread() } });
      event({ type: 'thread_started', thread: thread() });
      break;
    case 'turn/start': {
      send({ id: m.id, result: {} });
      const text = m.params.input.content.map((c) => c.text ?? `@${c.path}`).join('');
      void turn(text);
      break;
    }
    case 'thread/list':
      send({ id: m.id, result: { threads: [] } });
      break;
    case 'shutdown':
      send({ id: m.id, result: {} });
      process.exit(0);
      break;
    default:
      send({ id: m.id, result: {} });
  }
}
