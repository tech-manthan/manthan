import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import { beforeEach, describe, expect, it } from 'vitest';

import type { ApprovalRequest, Event, EventEnvelope, Item } from '../../src/protocol.ts';
import { absolute, ChatModel, decisionLabel, modelLabel, parseModel, toolSummary, userText } from '../../src/state.ts';
import { id, thread } from './fakeServer.ts';

const T = id('thr', 1);
const TURN = id('turn', 1);
let seq = 0;
const env = (event: Event, threadId = T): EventEnvelope => ({ thread_id: threadId, seq: seq++, at: seq, event });
const common = (n: number) => ({ id: id('item', n), turn_id: TURN, created_at: n });

function approval(n: number, detail: ApprovalRequest['prompt']['detail'], tool = 'edit'): ApprovalRequest {
  return {
    approval_id: id('apr', n),
    call_id: `call_${n}`,
    thread_id: T,
    turn_id: TURN,
    prompt: { tool, kind: 'edit', target: { type: 'none' }, summary: `Edit ${n}`, reason: 'default mode asks', detail, suggested_rules: ['Edit(src/**)'] },
  };
}

let m: ChatModel;
beforeEach(() => {
  seq = 0;
  m = new ChatModel();
  m.apply(env({ type: 'thread_started', thread: thread({ id: T }) }));
});

describe('ChatModel', () => {
  it('opens the thread from thread_started', () => {
    expect(m.state.thread).toEqual({ id: T, title: undefined, mode: 'default', model: 'local/test-model', cwd: '/work/demo' });
  });

  it('streams assistant text and ends it on completion', () => {
    m.apply(env({ type: 'turn_started', turn_id: TURN, model: { provider: 'p', model: 'm' } }));
    expect(m.state.running).toBe(true);
    expect(m.state.thread?.model).toBe('p/m');
    m.apply(env({ type: 'item_started', item: { ...common(1), type: 'assistant_text', text: '' } }));
    m.apply(env({ type: 'item_delta', item_id: id('item', 1), delta: { type: 'text', text: 'Hel' } }));
    m.apply(env({ type: 'item_delta', item_id: id('item', 1), delta: { type: 'text', text: 'lo' } }));
    expect(m.state.entries).toEqual([{ kind: 'assistant', id: id('item', 1), text: 'Hello', streaming: true }]);
    m.apply(env({ type: 'item_completed', item: { ...common(1), type: 'assistant_text', text: 'Hello.' } }));
    expect(m.state.entries[0]).toMatchObject({ text: 'Hello.', streaming: false });
  });

  it('creates an entry for a delta whose item_started it never saw', () => {
    m.apply(env({ type: 'item_delta', item_id: id('item', 7), delta: { type: 'reasoning', text: 'hmm' } }));
    expect(m.state.entries[0]).toMatchObject({ kind: 'reasoning', text: 'hmm', streaming: true });
  });

  it('follows a tool call with live output to its result', () => {
    const call = { ...common(2), type: 'tool_call' as const, call_id: 'call_1', tool: 'bash', input: {} };
    m.apply(env({ type: 'item_started', item: call }));
    m.apply(env({ type: 'item_delta', item_id: id('item', 2), delta: { type: 'tool_input', json: '{"command":"npm' } }));
    m.apply(env({ type: 'item_completed', item: { ...call, input: { command: 'npm test' } } }));
    m.apply(env({ type: 'item_started', item: { ...common(3), type: 'tool_result', call_id: 'call_1', duration_ms: 0, output: { content: '' } } }));
    m.apply(env({ type: 'item_delta', item_id: id('item', 3), delta: { type: 'tool_output', text: 'running 3 tests\n' } }));
    expect(m.state.entries[0]).toMatchObject({ kind: 'tool', tool: 'bash', summary: 'npm test', output: 'running 3 tests\n', running: true });
    m.apply(env({ type: 'item_completed', item: { ...common(3), type: 'tool_result', call_id: 'call_1', duration_ms: 1500, output: { content: 'ok', is_error: false } } }));
    expect(m.state.entries[0]).toMatchObject({ output: 'ok', running: false, isError: false, durationMs: 1500 });
  });

  it('marks failed tool results', () => {
    m.apply(env({ type: 'item_completed', item: { ...common(2), type: 'tool_call', call_id: 'c', tool: 'read', input: { path: 'x' } } }));
    m.apply(env({ type: 'item_completed', item: { ...common(3), type: 'tool_result', call_id: 'c', duration_ms: 1, output: { content: 'no such file', is_error: true } } }));
    expect(m.state.entries[0]).toMatchObject({ isError: true, running: false, summary: 'x' });
  });

  it('keeps approvals until they are decided', () => {
    const req = approval(1, { type: 'command', command: 'rm -rf build', cwd: '/work/demo' }, 'bash');
    m.apply(env({ type: 'approval_requested', request: req }));
    m.apply(env({ type: 'item_completed', item: { ...common(4), type: 'approval_request', approval_id: req.approval_id, call_id: req.call_id, prompt: req.prompt } }));
    expect(m.state.approvals).toHaveLength(1);
    expect(m.state.entries[0]).toMatchObject({ kind: 'approval', summary: 'Edit 1' });
    m.apply(env({ type: 'item_completed', item: { ...common(5), type: 'approval_decision', approval_id: req.approval_id, call_id: req.call_id, decision: { type: 'deny', note: 'use make clean' } } }));
    expect(m.state.approvals).toEqual([]);
    expect(m.state.entries[0]).toMatchObject({ decision: 'denied: use make clean' });
  });

  it('records approvals answered by the extension', () => {
    const req = approval(2, { type: 'fetch', url: 'x' });
    m.approvalAsked(req);
    m.approvalAsked(req);
    expect(m.state.approvals).toHaveLength(1);
    m.apply(env({ type: 'item_completed', item: { ...common(4), type: 'approval_request', approval_id: req.approval_id, call_id: req.call_id, prompt: req.prompt } }));
    m.approvalDone(req.approval_id, { type: 'allow_once' });
    expect(m.state.approvals).toEqual([]);
    expect(m.state.entries[0]).toMatchObject({ decision: 'allowed once' });
  });

  it('tracks changed files through approval, decision and result', () => {
    const req = approval(3, { type: 'file_change', path: '/work/demo/a.txt', diff: '' });
    m.apply(env({ type: 'item_completed', item: { ...common(2), type: 'tool_call', call_id: req.call_id, tool: 'edit', input: { path: 'a.txt' } } }));
    m.apply(env({ type: 'approval_requested', request: req }));
    expect(m.state.changes).toEqual([{ path: '/work/demo/a.txt', status: 'pending' }]);
    m.apply(env({ type: 'item_completed', item: { ...common(3), type: 'tool_result', call_id: req.call_id, duration_ms: 1, output: { content: 'ok' } } }));
    expect(m.state.changes).toEqual([{ path: '/work/demo/a.txt', status: 'applied' }]);
  });

  it('marks a denied change rejected, and a change made without approval applied', () => {
    const req = approval(4, { type: 'file_change', path: '/work/demo/b.txt', diff: '' });
    m.apply(env({ type: 'approval_requested', request: req }));
    m.apply(env({ type: 'item_completed', item: { ...common(5), type: 'approval_decision', approval_id: req.approval_id, call_id: req.call_id, decision: { type: 'deny' } } }));
    expect(m.state.changes).toEqual([{ path: '/work/demo/b.txt', status: 'rejected' }]);
    m.apply(env({ type: 'item_completed', item: { ...common(6), type: 'tool_call', call_id: 'w', tool: 'write', input: { path: 'src/c.txt', content: 'x' } } }));
    m.apply(env({ type: 'item_completed', item: { ...common(7), type: 'tool_result', call_id: 'w', duration_ms: 1, output: { content: 'ok' } } }));
    expect(m.state.changes[1]).toEqual({ path: '/work/demo/src/c.txt', status: 'applied' });
  });

  it('keeps todos, usage, mode, model and title', () => {
    m.apply(env({ type: 'todos_updated', todos: [{ content: 'a', status: 'in_progress' }] }));
    m.apply(env({ type: 'token_usage', turn_id: TURN, last: { input_tokens: 5, output_tokens: 1 }, turn_total: { input_tokens: 10, output_tokens: 2 }, context: { used_tokens: 500, limit_tokens: 8000, exact: true } }));
    m.apply(env({ type: 'mode_changed', mode: 'plan' }));
    m.apply(env({ type: 'model_changed', model: { provider: 'a', model: 'b/c' } }));
    m.apply(env({ type: 'title_changed', title: 'Fix it' }));
    expect(m.state.todos).toHaveLength(1);
    expect(m.state.usage).toMatchObject({ turnTokens: 12, context: { used_tokens: 500 } });
    expect(m.state.thread).toMatchObject({ mode: 'plan', model: 'a/b/c', title: 'Fix it' });
  });

  it('ends a turn: totals, interrupted and failed', () => {
    m.apply(env({ type: 'turn_started', turn_id: TURN, model: { provider: 'p', model: 'm' } }));
    m.apply(env({ type: 'item_started', item: { ...common(1), type: 'assistant_text', text: '' } }));
    m.apply(env({ type: 'turn_completed', turn_id: TURN, status: 'interrupted', usage: { input_tokens: 100, output_tokens: 20 } }));
    expect(m.state.running).toBe(false);
    expect(m.state.usage.totalTokens).toBe(120);
    expect(m.state.entries[0]).toMatchObject({ streaming: false });
    expect(m.state.entries[1]).toMatchObject({ kind: 'notice', text: 'Stopped.' });
    m.apply(env({ type: 'turn_completed', turn_id: TURN, status: 'failed', usage: { input_tokens: 1, output_tokens: 0 }, error: { code: 'provider_unavailable', message: 'the model is down' } as never }));
    expect(m.state.entries[2]).toMatchObject({ kind: 'error', message: 'the model is down' });
    expect(m.state.usage.totalTokens).toBe(121);
  });

  it('ignores other threads, repeated events and unknown kinds', () => {
    expect(m.apply(env({ type: 'warning', message: 'x' }, id('thr', 2)))).toBe(false);
    const e = env({ type: 'warning', message: 'once' });
    expect(m.apply(e)).toBe(true);
    expect(m.apply(e)).toBe(false);
    expect(m.apply(env({ type: 'something_new', what: 1 } as unknown as Event))).toBe(true);
    expect(m.state.entries).toEqual([{ kind: 'notice', id: expect.any(String), text: 'once', tone: 'warn' }]);
  });

  it('does not let a subagent thread take over', () => {
    const child = id('thr', 9);
    expect(m.apply({ thread_id: child, seq: 0, at: 0, event: { type: 'thread_started', thread: thread({ id: child }) } })).toBe(false);
    expect(m.state.thread?.id).toBe(T);
  });

  it('shows warnings, hook failures, compaction, subagents and questions', () => {
    m.apply(env({ type: 'hook_completed', name: 'lint', event: 'PostToolUse', status: 'blocked', duration_ms: 3, message: 'fails lint' }));
    m.apply(env({ type: 'hook_completed', name: 'ok', event: 'Stop', status: 'succeeded', duration_ms: 3 }));
    m.apply(env({ type: 'compacted', tokens_before: 9000, tokens_after: 2000 }));
    m.apply(env({ type: 'subagent_started', subagent: { agent: 'explorer', model: { provider: 'p', model: 'm' }, parent_call_id: 'c', thread_id: id('thr', 3) } }));
    m.apply(env({ type: 'subagent_completed', status: 'completed', summary: 'found it', thread_id: id('thr', 3) }));
    const q = { id: id('inp', 1), message: 'Which?', source: { type: 'ask_user' as const, call_id: 'c' }, turn_id: TURN };
    m.apply(env({ type: 'input_requested', request: q }));
    expect(m.state.questions).toHaveLength(1);
    m.apply(env({ type: 'input_resolved', request_id: q.id }));
    expect(m.state.questions).toHaveLength(0);
    expect(m.state.entries.map((e) => (e.kind === 'notice' ? e.text : e.kind))).toEqual([
      'Hook lint (PostToolUse) blocked: fails lint',
      'Context compacted: 9000 to 2000 tokens.',
      'Subagent explorer started.',
      'Subagent finished: found it',
    ]);
  });

  it('keeps checkpoints and drops them on rewind', () => {
    const ck = (n: number) => ({ id: id('ckpt', n), created_at: n, through_item: id('item', n), turn_id: TURN, files: ['a'] });
    m.apply(env({ type: 'checkpoint_created', checkpoint: ck(1) }));
    m.apply(env({ type: 'checkpoint_created', checkpoint: ck(2) }));
    m.apply(env({ type: 'rewound', checkpoint_id: id('ckpt', 2), scope: 'files', before: true }));
    expect(m.state.checkpoints.map((c) => c.id)).toEqual([id('ckpt', 1)]);
    expect(m.state.entries[0]).toMatchObject({ text: 'Restored files to a checkpoint.' });
  });

  it('replays a stored transcript and opens threads fresh', () => {
    m.open(thread({ id: id('thr', 5), title: 'Old one' }));
    expect(m.state.entries).toEqual([]);
    const items: Item[] = [
      { ...common(1), type: 'user_message', content: [{ type: 'text', text: 'look at' }, { type: 'mention', path: 'a.rs' }] },
      { ...common(2), type: 'assistant_text', text: 'Done.' },
    ];
    for (const item of items) m.replay({ thread_id: id('thr', 5), seq: -1, at: 0, event: { type: 'item_completed', item } });
    expect(m.state.entries).toMatchObject([
      { kind: 'user', text: 'look at @a.rs', mentions: ['a.rs'] },
      { kind: 'assistant', text: 'Done.', streaming: false },
    ]);
    expect(m.state.thread?.title).toBe('Old one');
  });

  it('handles attachments', () => {
    const a = m.addAttachment({ kind: 'file', label: '@a', value: 'a' });
    expect(m.addAttachment({ kind: 'file', label: '@a', value: 'a' })).toBe(a);
    m.addAttachment({ kind: 'diagnostics', label: 'Problems', value: 'x' });
    m.removeAttachment(a.id);
    expect(m.state.attachments.map((x) => x.kind)).toEqual(['diagnostics']);
    expect(m.takeAttachments()).toHaveLength(1);
    expect(m.state.attachments).toEqual([]);
  });

  it('clears what waits when the connection drops', () => {
    m.apply(env({ type: 'turn_started', turn_id: TURN, model: { provider: 'p', model: 'm' } }));
    m.approvalAsked(approval(9, { type: 'fetch', url: 'u' }));
    m.setConnection('failed', 'gone');
    expect(m.state).toMatchObject({ connection: 'failed', problem: 'gone', running: false, approvals: [] });
  });

  it('reads every event of the protocol fixtures without failing', () => {
    const fixture = join(__dirname, '../../../../crates/manthan-agent-protocol/tests/fixtures/events.jsonl');
    const lines = readFileSync(fixture, 'utf8').split('\n').filter(Boolean);
    const model = new ChatModel();
    for (const line of lines) model.apply(JSON.parse(line) as EventEnvelope);
    const s = model.state;
    expect(s.thread).toBeDefined();
    expect(s.entries.length).toBeGreaterThan(0);
    expect(s.todos.length).toBeGreaterThan(0);
  });
});

describe('helpers', () => {
  it('labels and parses models', () => {
    expect(modelLabel({ provider: 'a', model: 'b' })).toBe('a/b');
    expect(modelLabel(null)).toBe('');
    expect(parseModel(' a/b/c ')).toEqual({ provider: 'a', model: 'b/c' });
    expect(parseModel('abc')).toBeUndefined();
    expect(parseModel('/x')).toBeUndefined();
    expect(parseModel('x/')).toBeUndefined();
  });

  it('summarises tool inputs', () => {
    expect(toolSummary('bash', { command: 'ls\n -la' })).toBe('ls -la');
    expect(toolSummary('read', { path: 'a.rs' })).toBe('a.rs');
    expect(toolSummary('x', { n: 1 })).toBe('{"n":1}');
    expect(toolSummary('x', 'raw')).toBe('raw');
    expect(toolSummary('x', null)).toBe('x');
    expect(toolSummary('bash', { command: 'a'.repeat(300) })).toHaveLength(120);
  });

  it('writes user text and decisions', () => {
    expect(userText([{ type: 'text', text: 'see' }, { type: 'image', source: { type: 'url', url: 'u' } }])).toEqual({ text: 'see [image]', mentions: [] });
    expect(decisionLabel({ type: 'allow_session', rule: 'R' })).toBe('allowed for this session (R)');
    expect(decisionLabel({ type: 'allow_always', rule: 'R' })).toBe('always allowed (R)');
    expect(decisionLabel({ type: 'edit_then_allow', input: {} })).toBe('allowed after changes');
    expect(decisionLabel({ type: 'deny' })).toBe('denied');
  });

  it('resolves paths against the working directory', () => {
    expect(absolute('a/b', '/w')).toBe('/w/a/b');
    expect(absolute('./a', '/w/')).toBe('/w/a');
    expect(absolute('/x', '/w')).toBe('/x');
    expect(absolute('C:\\x', 'D:\\w')).toBe('C:\\x');
    expect(absolute('a', 'D:\\w')).toBe('D:\\w\\a');
    expect(absolute('a', undefined)).toBe('a');
  });
});
