// End to end: the real `manthan app-server` binary, driven through this client, with a local
// mock of an OpenAI-compatible model server (no network, no real model).
//
// The binary: `MANTHAN_BIN`, else `$CARGO_TARGET_DIR/debug/manthan`, else
// `<repo>/target/debug/manthan` (build it with `cargo build -p manthan-cli`). Without one the
// test is skipped, except under CI, where it fails.

import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { AgentClient, RpcError } from '../src/index.ts';
import type { ApprovalRequestParams } from '../src/index.ts';

const root = join(import.meta.dirname, '..', '..', '..', '..');

function binary(): string | undefined {
  const candidates = [
    process.env.MANTHAN_BIN,
    process.env.CARGO_TARGET_DIR && join(process.env.CARGO_TARGET_DIR, 'debug', 'manthan'),
    join(root, 'target', 'debug', 'manthan'),
  ];
  return candidates.find((c): c is string => typeof c === 'string' && c !== '' && existsSync(c));
}

function chunk(delta: object, finish: string | null = null): string {
  const body = { id: 'chatcmpl-test', object: 'chat.completion.chunk', created: 1, model: 'tiny', choices: [{ index: 0, delta, finish_reason: finish }] };
  return `data: ${JSON.stringify(body)}\n\n`;
}

const usage = `data: ${JSON.stringify({ id: 'chatcmpl-test', object: 'chat.completion.chunk', created: 1, model: 'tiny', choices: [], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })}\n\n`;

function sseText(text: string): string {
  let out = chunk({ role: 'assistant', content: '' });
  for (const word of text.split(/(?<= )/)) out += chunk({ content: word });
  return `${out}${chunk({}, 'stop')}${usage}data: [DONE]\n\n`;
}

function sseToolCall(id: string, name: string, args: object): string {
  let out = chunk({ role: 'assistant', content: null });
  out += chunk({ tool_calls: [{ index: 0, id, type: 'function', function: { name, arguments: JSON.stringify(args) } }] });
  return `${out}${chunk({}, 'tool_calls')}${usage}data: [DONE]\n\n`;
}

/** Serves the scripted streams in order to `POST .../chat/completions`. */
async function mockModel(replies: string[]): Promise<{ server: Server; url: string; requests: unknown[] }> {
  const requests: unknown[] = [];
  const server = createServer((req, res) => {
    let body = '';
    req.on('data', (c: Buffer) => {
      body += c.toString();
    });
    req.on('end', () => {
      if (req.method !== 'POST' || !req.url?.endsWith('/chat/completions')) {
        res.writeHead(404).end();
        return;
      }
      requests.push(JSON.parse(body));
      const reply = replies.shift();
      if (reply === undefined) {
        res.writeHead(500, { 'content-type': 'application/json' }).end('{"error":{"message":"script ran out"}}');
        return;
      }
      res.writeHead(200, { 'content-type': 'text/event-stream' }).end(reply);
    });
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address() as AddressInfo;
  return { server, url: `http://127.0.0.1:${port}`, requests };
}

function setup(modelUrl: string): { home: string; repo: string; cleanup: () => void } {
  const base = realpathSync(mkdtempSync(join(tmpdir(), 'manthan-agent-sdk-')));
  const home = join(base, 'home');
  const repo = join(base, 'repo');
  mkdirSync(join(home, '.manthan'), { recursive: true });
  mkdirSync(join(repo, '.git'), { recursive: true });
  writeFileSync(join(repo, 'notes.txt'), 'the answer is 42\n');
  writeFileSync(
    join(home, '.manthan', 'config.toml'),
    `model = { provider = "local", model = "tiny" }

[providers.local]
kind = "openai-compatible"
base_url = "${modelUrl}/v1"
max_retries = 0
first_byte_timeout = 10

[providers.local.models.tiny]
context_window = 8192
max_output_tokens = 1024
tool_calling = true

[store]
sync_transcripts = false

[app_server]
enabled = true
`,
  );
  return { home, repo, cleanup: () => rmSync(base, { recursive: true, force: true }) };
}

test('a full turn against the real app-server, with an approval', async (t) => {
  const bin = binary();
  if (!bin) {
    if (process.env.CI) assert.fail('no manthan binary: set MANTHAN_BIN or build it with `cargo build -p manthan-cli`');
    t.skip('no manthan binary (set MANTHAN_BIN or run `cargo build -p manthan-cli`)');
    return;
  }
  const model = await mockModel([
    sseToolCall('call_1', 'read', { path: 'notes.txt' }),
    sseToolCall('call_2', 'bash', { command: 'rm notes.txt' }),
    sseText('I read the notes and removed them.'),
  ]);
  const dir = setup(model.url);
  const approvals: ApprovalRequestParams[] = [];
  const client = await AgentClient.spawn({
    command: bin,
    cwd: dir.repo,
    env: { PATH: process.env.PATH ?? '', HOME: dir.home, MANTHAN_CLI_HOME: join(dir.home, '.manthan'), NO_COLOR: '1' },
    clientInfo: { name: 'sdk-e2e', version: '0' },
    onApproval: (params) => {
      approvals.push(params);
      return { decision: { type: 'allow_once' } };
    },
  });
  try {
    assert.equal(client.server?.protocol_version, '1.0');
    assert.equal(client.server?.server_info.name, 'manthan');

    const opened = await client.startThread({ cwd: dir.repo });
    assert.equal(opened.thread.cwd, dir.repo);
    assert.equal(opened.thread.model.model, 'tiny');
    const result = await client.runTurn(opened.thread.id, 'Read the notes, then delete them.');
    assert.equal(result.status, 'completed');
    const types = result.events.map((e) => e.event.type);
    assert.equal(types[0], 'turn_started');
    assert.ok(types.includes('approval_requested'));
    assert.ok(types.includes('item_delta'));
    const seqs = result.events.map((e) => e.seq);
    assert.deepEqual(seqs, seqs.map((_, i) => (seqs[0] ?? 0) + i), 'no gaps');
    assert.equal(approvals.length, 1);
    assert.equal(approvals[0]?.request.prompt.tool, 'bash');
    assert.equal(existsSync(join(dir.repo, 'notes.txt')), false, 'the approved command ran');
    assert.equal(model.requests.length, 3);

    const listed = await client.request('thread/list', {});
    assert.equal(listed.threads[0]?.id, opened.thread.id);
    const read = await client.request('thread/read', { thread_id: opened.thread.id });
    assert.equal(read.turns.length, 1);
    assert.equal(read.turns[0]?.status, 'completed');

    await assert.rejects(
      client.request('turn/start', { thread_id: 'thr_01kd7jw400e008000000000001', input: { content: [] } }),
      (e: unknown) => e instanceof RpcError && e.codeName === 'thread_not_found',
    );
  } finally {
    await client.close();
    await new Promise<void>((resolve) => model.server.close(() => resolve()));
    dir.cleanup();
  }
});
