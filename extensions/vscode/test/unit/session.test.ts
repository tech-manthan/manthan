// The session against a fake app-server speaking the protocol over in-memory streams.
import { afterEach, describe, expect, it } from 'vitest';

import type { ApprovalDecision, ApprovalRequest, InputRequest, InputResponse } from '../../src/protocol.ts';
import { AgentSession, describeError, lastLine, tracing, type SessionHooks } from '../../src/session.ts';
import { RpcError } from '../../src/protocol.ts';
import { FakeServer, id, thread, until } from './fakeServer.ts';

const TURN = id('turn', 1);

interface Harness {
  server: FakeServer;
  session: AgentSession;
  approvals: { request: ApprovalRequest; signal: AbortSignal; answer: (d: ApprovalDecision) => void }[];
  questions: { request: InputRequest; answer: (r: InputResponse) => void }[];
  log: string[];
  changes: number;
}

const open: AgentSession[] = [];

function harness(options: { model?: string; files?: string[] } = {}): Harness {
  const server = new FakeServer();
  const h: Harness = { server, session: undefined as never, approvals: [], questions: [], log: [], changes: 0 };
  const hooks: SessionHooks = {
    approve: (request, signal) => new Promise((answer) => h.approvals.push({ request, signal, answer })),
    answer: (request) => new Promise((answer) => h.questions.push({ request, answer })),
    changed: () => {
      h.changes += 1;
    },
    log: (l) => h.log.push(l),
    isFile: async (p) => (options.files ?? []).includes(p),
  };
  h.session = new AgentSession(hooks, () => server.launched(), {
    cwd: '/work/demo',
    model: options.model ?? '',
    mode: 'default',
    clientInfo: { name: 'manthan-vscode', version: '0.1.0' },
  });
  open.push(h.session);
  return h;
}

afterEach(async () => {
  for (const s of open.splice(0)) await s.stop().catch(() => undefined);
});

function approval(n: number): ApprovalRequest {
  return {
    approval_id: id('apr', n),
    call_id: `call_${n}`,
    thread_id: id('thr', 1),
    turn_id: TURN,
    prompt: { tool: 'bash', kind: 'execute', target: { type: 'command', command: 'make' } as never, summary: 'Run `make`', reason: 'asks', detail: { type: 'command', command: 'make', cwd: '/work/demo' } },
  };
}

describe('AgentSession', () => {
  it('runs the handshake and opens a thread in the workspace', async () => {
    const h = harness({ model: 'local/other-model' });
    await h.session.start();
    const init = h.server.sent('initialize')[0]!;
    expect(init.params).toMatchObject({
      client_info: { name: 'manthan-vscode', version: '0.1.0' },
      protocol_version: '1.0',
      capabilities: { approvals: true, input_requests: true },
    });
    await h.server.waitFor('initialized');
    const start = h.server.sent('thread/start')[0]!;
    expect(start.params).toEqual({ cwd: '/work/demo', mode: 'default', model: { provider: 'local', model: 'other-model' } });
    expect(h.session.model.state.connection).toBe('ready');
    expect(h.session.threadId).toBe(id('thr', 1));
    expect(h.session.server?.server_info.version).toBe('test');
    expect(h.log[0]).toContain('connected to manthan test');
  });

  it('ignores a model setting that is not provider/model', async () => {
    const h = harness({ model: 'just-a-name' });
    await h.session.start();
    expect(h.server.sent('thread/start')[0]!.params).toMatchObject({ model: null });
    expect(h.log.some((l) => l.includes('ignoring manthan.model'))).toBe(true);
  });

  it('streams a turn into the chat model', async () => {
    const h = harness({ files: ['src/lib.rs'] });
    await h.session.start();
    const t = h.session.threadId!;
    h.server.handlers.set('turn/start', () => {
      setImmediate(() => {
        h.server.event(t, { type: 'turn_started', turn_id: TURN, model: { provider: 'local', model: 'test-model' } });
        h.server.event(t, { type: 'item_started', item: { id: id('item', 1), turn_id: TURN, created_at: 1, type: 'assistant_text', text: '' } });
        h.server.event(t, { type: 'item_delta', item_id: id('item', 1), delta: { type: 'text', text: 'Reading ' } });
        h.server.event(t, { type: 'item_delta', item_id: id('item', 1), delta: { type: 'text', text: 'lib.rs' } });
        h.server.event(t, { type: 'turn_completed', turn_id: TURN, status: 'completed', usage: { input_tokens: 10, output_tokens: 3 } });
      });
      return {};
    });
    await until(() => h.session.model.state.thread !== undefined, 'the thread');
    await h.session.send('explain @src/lib.rs and @missing.rs');
    const sent = h.server.sent('turn/start')[0]!;
    expect(sent.params).toEqual({
      thread_id: t,
      input: { content: [{ type: 'text', text: 'explain ' }, { type: 'mention', path: 'src/lib.rs' }, { type: 'text', text: ' and @missing.rs' }] },
    });
    await until(() => h.session.model.state.usage.totalTokens === 13, 'the end of the turn');
    expect(h.session.model.state.entries).toEqual([{ kind: 'assistant', id: id('item', 1), text: 'Reading lib.rs', streaming: false }]);
    expect(h.changes).toBeGreaterThan(3);
  });

  it('steers a running turn and interrupts it', async () => {
    const h = harness();
    await h.session.start();
    const t = h.session.threadId!;
    h.server.event(t, { type: 'turn_started', turn_id: TURN, model: { provider: 'p', model: 'm' } });
    await until(() => h.session.model.state.running, 'the turn to start');
    await h.session.send('also run the linter');
    expect(h.server.sent('turn/steer')).toHaveLength(1);
    await h.session.interrupt();
    expect(h.server.sent('turn/interrupt')[0]!.params).toEqual({ thread_id: t });
  });

  it('sends attachments and gives them back when the send fails', async () => {
    const h = harness();
    await h.session.start();
    h.session.model.addAttachment({ kind: 'diagnostics', label: 'Problems', value: 'Problems: none' });
    h.server.handlers.set('turn/start', () => {
      throw { code: -32004, message: 'a turn is running' };
    });
    await expect(h.session.send('go')).rejects.toBeInstanceOf(RpcError);
    expect(h.session.model.state.attachments).toHaveLength(1);
    h.server.handlers.set('turn/start', () => ({}));
    await h.session.send('go');
    expect(h.server.sent('turn/start')[1]!.params).toMatchObject({ input: { content: [{ type: 'text', text: 'go\n\nProblems: none' }] } });
    expect(h.session.model.state.attachments).toEqual([]);
  });

  it('answers approvals through the hook, and the server gets the decision', async () => {
    const h = harness();
    await h.session.start();
    const { answer } = h.server.request('approval/request', { request: approval(1) });
    await until(() => h.approvals.length === 1, 'the approval hook');
    expect(h.session.model.state.approvals).toHaveLength(1);
    h.approvals[0]!.answer({ type: 'allow_session', rule: 'Bash(make:*)' });
    const reply = await answer;
    expect(reply.result).toEqual({ decision: { type: 'allow_session', rule: 'Bash(make:*)' } });
    expect(h.session.model.state.approvals).toEqual([]);
  });

  it('drops an approval the server withdraws', async () => {
    const h = harness();
    await h.session.start();
    const { id: rid } = h.server.request('approval/request', { request: approval(2) });
    await until(() => h.approvals.length === 1, 'the approval hook');
    h.server.notify('$/cancelRequest', { id: rid });
    await until(() => h.approvals[0]!.signal.aborted, 'the abort');
    await until(() => h.session.model.state.approvals.length === 0, 'the approval to go');
  });

  it('answers questions through the hook', async () => {
    const h = harness();
    await h.session.start();
    const request: InputRequest = { id: id('inp', 1), message: 'Which file?', source: { type: 'ask_user', call_id: 'c' }, turn_id: TURN };
    const { answer } = h.server.request('input/request', { request });
    await until(() => h.questions.length === 1, 'the question hook');
    expect(h.session.model.state.questions).toHaveLength(1);
    h.questions[0]!.answer({ type: 'accept', content: 'main.rs' });
    expect((await answer).result).toEqual({ response: { type: 'accept', content: 'main.rs' } });
    expect(h.session.model.state.questions).toEqual([]);
  });

  it('changes the mode and sends other operations', async () => {
    const h = harness();
    await h.session.start();
    await h.session.setMode('plan');
    await h.session.op({ type: 'compact' });
    expect(h.server.sent('thread/op').map((m) => m.params)).toEqual([
      { thread_id: h.session.threadId, op: { type: 'set_mode', mode: 'plan' } },
      { thread_id: h.session.threadId, op: { type: 'compact' } },
    ]);
    await h.session.newThread();
    expect(h.server.sent('thread/start')[1]!.params).toMatchObject({ mode: 'plan' });
    await h.server.waitFor('thread/close');
  });

  it('lists and resumes threads, replaying the transcript', async () => {
    const h = harness();
    await h.session.start();
    const old = thread({ id: id('thr', 7), title: 'Earlier' });
    h.server.handlers.set('thread/list', () => ({ threads: [old] }));
    h.server.handlers.set('thread/read', () => ({
      thread: old,
      turns: [
        {
          id: TURN,
          thread_id: old.id,
          started_at: 1,
          status: 'completed',
          model: old.model,
          usage: { input_tokens: 1, output_tokens: 1 },
          items: [
            { id: id('item', 1), turn_id: TURN, created_at: 1, type: 'user_message', content: [{ type: 'text', text: 'hi' }] },
            { id: id('item', 2), turn_id: TURN, created_at: 2, type: 'assistant_text', text: 'hello' },
          ],
        },
      ],
    }));
    h.server.handlers.set('thread/resume', () => ({ thread: old }));
    expect(await h.session.listThreads('fix')).toEqual([old]);
    expect(h.server.sent('thread/list')[0]!.params).toEqual({ project_root: null, query: 'fix', limit: 50 });
    await h.session.resume(old.id);
    expect(h.session.threadId).toBe(old.id);
    expect(h.session.model.state.thread?.title).toBe('Earlier');
    expect(h.session.model.state.entries.map((e) => e.kind)).toEqual(['user', 'assistant']);
    expect(h.server.sent('thread/resume')[0]!.params).toEqual({ thread_id: old.id, cwd: '/work/demo' });
  });

  it('fails the start with what the server printed when it exits at once', async () => {
    const h = harness();
    h.server.handlers.set('initialize', () => new Promise(() => undefined));
    h.server.stderr = 'Error: the app-server is off: set `[app_server] enabled = true` in config.toml\n';
    setImmediate(() => h.server.close(1));
    await expect(h.session.start()).rejects.toThrow(/app-server is off/);
    expect(h.session.model.state).toMatchObject({ connection: 'failed', problem: expect.stringContaining('app-server is off') });
  });

  it('reports a launch that throws', async () => {
    const session = new AgentSession(
      { approve: async () => ({ type: 'deny' }), answer: async () => ({ type: 'cancel' }), changed: () => undefined, log: () => undefined, isFile: async () => false },
      () => {
        throw Object.assign(new Error('spawn manthan ENOENT'), { code: 'ENOENT' });
      },
      { cwd: '/w', model: '', mode: 'default', clientInfo: { name: 'x', version: '0' } },
    );
    await expect(session.start()).rejects.toThrow();
    expect(session.model.state.problem).toContain('binary was not found');
  });

  it('marks the connection failed when the server goes away', async () => {
    const h = harness();
    await h.session.start();
    h.server.stderr = 'panic: out of memory\n';
    h.server.close(101);
    await until(() => h.session.model.state.connection === 'failed', 'the failure');
    expect(h.session.model.state.problem).toBe('The agent stopped: panic: out of memory');
    await expect(h.session.send('x')).rejects.toThrow('The agent is not running.');
  });

  it('stops with shutdown', async () => {
    const h = harness();
    await h.session.start();
    await h.session.stop();
    expect(h.server.sent('shutdown')).toHaveLength(1);
    expect(h.session.model.state.connection).toBe('stopped');
  });
});

describe('helpers', () => {
  it('traces messages both ways', async () => {
    const server = new FakeServer();
    const lines: string[] = [];
    const t = tracing(server.launched().transport, (l) => lines.push(l));
    t.send('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}');
    const it = t.messages()[Symbol.asyncIterator]();
    await it.next();
    expect(lines[0]).toMatch(/^--> /);
    expect(lines[1]).toMatch(/^<-- .*"result"/);
    server.close();
  });

  it('describes errors for people', () => {
    expect(describeError(new RpcError({ code: -32003, message: 'no such thread' }))).toBe('no such thread (thread_not_found)');
    expect(describeError(new RpcError({ code: -1, message: 'odd' }))).toBe('odd');
    expect(describeError('plain')).toBe('plain');
    expect(lastLine('a\n\n  b  \n\n')).toBe('b');
    expect(lastLine('')).toBeUndefined();
  });
});
