// The client against a scripted server over in-memory streams.

import assert from 'node:assert/strict';
import { PassThrough } from 'node:stream';
import { createInterface } from 'node:readline';
import { test } from 'node:test';

import { AgentClient, ConnectionClosed, ERROR_CODES, RpcError, lineTransport, parseMessage } from '../src/index.ts';
import type { EventEnvelope, Message } from '../src/index.ts';

const THREAD = 'thr_01kd7jw400e008000000000001';

/** The server's end: read what the client sent, write what it should get. */
class FakeServer {
  readonly toClient = new PassThrough();
  readonly fromClient = new PassThrough();
  readonly #lines: AsyncIterator<string>;

  constructor() {
    this.#lines = createInterface({ input: this.fromClient })[Symbol.asyncIterator]();
  }

  async next(): Promise<Message> {
    const { value, done } = await this.#lines.next();
    assert.equal(done, false, 'the client closed');
    const m = parseMessage(value as string);
    assert.ok(m, `not a message: ${value}`);
    return m;
  }

  send(m: object): void {
    this.toClient.write(`${JSON.stringify({ jsonrpc: '2.0', ...m })}\n`);
  }

  /** Answers the handshake. */
  async handshake(): Promise<Message> {
    const init = await this.next();
    assert.equal(init.method, 'initialize');
    this.send({ id: init.id, result: { protocol_version: '1.0', server_info: { name: 'manthan', version: 't' }, home: '/h' } });
    const done = await this.next();
    assert.equal(done.method, 'initialized');
    return init;
  }

  event(seq: number, event: object): void {
    this.send({ method: 'thread/event', params: { thread_id: THREAD, seq, at: 1, event } });
  }
}

async function connected(options: Parameters<typeof AgentClient.connect>[1] = {}) {
  const server = new FakeServer();
  const clientPromise = AgentClient.connect(lineTransport(server.toClient, server.fromClient), options);
  const init = await server.handshake();
  const client = await clientPromise;
  return { server, client, init };
}

test('the handshake sends the version and the capabilities the handlers imply', async () => {
  const { client, init } = await connected({ onApproval: () => ({ decision: { type: 'allow_once' } }), optOutEvents: ['item_delta'] });
  const params = init.params as Record<string, unknown>;
  assert.equal(params.protocol_version, '1.0');
  assert.deepEqual(params.capabilities, { approvals: true, input_requests: false, opt_out_events: ['item_delta'] });
  assert.equal(client.server?.home, '/h');
});

test('a refused handshake rejects with the error', async () => {
  const server = new FakeServer();
  const connecting = AgentClient.connect(lineTransport(server.toClient, server.fromClient));
  const init = await server.next();
  server.send({ id: init.id, error: { code: ERROR_CODES.unsupported_version, message: 'no', data: { server: '2.0' } } });
  await assert.rejects(connecting, (e: unknown) => {
    assert.ok(e instanceof RpcError);
    assert.equal(e.codeName, 'unsupported_version');
    assert.deepEqual(e.data, { server: '2.0' });
    return true;
  });
});

test('answers match their requests in any order; errors carry code and data', async () => {
  const { server, client } = await connected();
  const list = client.request('thread/list', {});
  const read = client.request('thread/read', { thread_id: THREAD });
  const a = await server.next();
  const b = await server.next();
  server.send({ id: b.id, error: { code: -32003, message: 'gone' } });
  server.send({ id: a.id, result: { threads: [] } });
  assert.deepEqual(await list, { threads: [] });
  await assert.rejects(read, (e: unknown) => e instanceof RpcError && e.codeName === 'thread_not_found');
  // Garbage and unknown answers are ignored.
  server.toClient.write('not json\n{"jsonrpc":"1.0"}\n');
  server.send({ id: 999, result: {} });
  const again = client.request('thread/list', { limit: 1 });
  const c = await server.next();
  server.send({ id: c.id, result: { threads: [] } });
  assert.deepEqual(await again, { threads: [] });
});

test('aborting a request sends $/cancelRequest', async () => {
  const { server, client } = await connected();
  const controller = new AbortController();
  const slow = client.request('thread/list', {}, { signal: controller.signal });
  const sent = await server.next();
  controller.abort(new Error('not needed'));
  await assert.rejects(slow, /not needed/);
  const cancel = await server.next();
  assert.equal(cancel.method, '$/cancelRequest');
  assert.deepEqual(cancel.params, { id: sent.id });
  // The late answer goes nowhere.
  server.send({ id: sent.id, error: { code: -32800, message: 'cancelled' } });
});

test('runTurn collects the thread events until turn_completed and answers approvals', async () => {
  const seen: string[] = [];
  const { server, client } = await connected({
    onApproval: (params) => {
      seen.push(params.request.prompt.tool);
      return { decision: { type: 'allow_once' } };
    },
  });
  const all: EventEnvelope[] = [];
  client.onEvent((e) => all.push(e));
  const turn = client.runTurn(THREAD, 'hello');
  const start = await server.next();
  assert.equal(start.method, 'turn/start');
  assert.deepEqual(start.params, { thread_id: THREAD, input: { content: [{ type: 'text', text: 'hello' }] } });
  server.send({ id: start.id, result: {} });
  server.event(1, { type: 'turn_started', turn_id: 'turn_01kd7jw400e008000000000001', model: { provider: 'p', model: 'm' } });
  server.send({ id: 'srv-1', method: 'approval/request', params: { request: { prompt: { tool: 'bash' } } } });
  const answer = await server.next();
  assert.deepEqual(answer, { jsonrpc: '2.0', id: 'srv-1', result: { decision: { type: 'allow_once' } } });
  // Another thread's events are not part of this turn.
  server.send({ method: 'thread/event', params: { thread_id: 'thr_other', seq: 4, at: 1, event: { type: 'warning', message: 'x' } } });
  server.event(2, { type: 'turn_completed', turn_id: 'turn_01kd7jw400e008000000000001', status: 'completed', usage: {} });
  const result = await turn;
  assert.equal(result.status, 'completed');
  assert.deepEqual(result.events.map((e) => e.seq), [1, 2]);
  assert.deepEqual(seen, ['bash']);
  assert.equal(all.length, 3);
});

test('a withdrawn request aborts its handler and gets no answer; a failing handler answers an error', async () => {
  let aborted = false;
  const { server, client } = await connected({
    onApproval: (_params, signal) =>
      new Promise((_resolve, reject) => {
        signal.addEventListener('abort', () => {
          aborted = true;
          reject(new Error('withdrawn'));
        });
      }),
    onInput: () => {
      throw new Error('no user here');
    },
  });
  server.send({ id: 'srv-1', method: 'approval/request', params: {} });
  server.send({ method: '$/cancelRequest', params: { id: 'srv-1' } });
  server.send({ id: 'srv-2', method: 'input/request', params: {} });
  const answer = await server.next();
  assert.equal(answer.id, 'srv-2');
  assert.equal(answer.error?.code, ERROR_CODES.internal_error);
  assert.equal(answer.error?.message, 'no user here');
  assert.equal(aborted, true);
  server.send({ id: 'srv-3', method: 'something/else', params: {} });
  const unknown = await server.next();
  assert.equal(unknown.error?.code, ERROR_CODES.method_not_found);
  void client;
});

test('without handlers server requests are refused', async () => {
  const { server } = await connected();
  server.send({ id: 7, method: 'approval/request', params: {} });
  const answer = await server.next();
  assert.equal(answer.id, 7);
  assert.equal(answer.error?.code, ERROR_CODES.method_not_found);
});

test('a closed connection fails what is pending and ends event streams', async () => {
  const { server, client } = await connected();
  const events = client.events(THREAD);
  const pending = client.request('thread/list', {});
  await server.next();
  server.toClient.end();
  await assert.rejects(pending, (e: unknown) => e instanceof ConnectionClosed);
  assert.deepEqual(await events.next(), { value: undefined, done: true });
  await assert.rejects(client.request('thread/list', {}), ConnectionClosed);
  await client.closed;
});

test('lineTransport refuses messages with newlines and parseMessage rejects non-objects', () => {
  const t = lineTransport(new PassThrough(), new PassThrough());
  assert.throws(() => t.send('{\n}'), /newline/);
  assert.equal(parseMessage('[1]'), undefined);
  assert.equal(parseMessage('null'), undefined);
  assert.equal(parseMessage('{"jsonrpc":"2.0","id":1,"result":{}}')?.id, 1);
});
