// End to end: the session against the real `manthan app-server`, started the way the extension
// starts it (app-server switched on by the environment, not by config.toml), with a local mock
// of an OpenAI-compatible model server. Checks that the diff of a real file-change approval
// applies to the file on disk, and that accepting some hunks writes only those.
//
// The binary: MANTHAN_BIN, else <repo>/target/debug/manthan (`cargo build -p manthan-cli`).
// Skipped without one, except when MANTHAN_E2E_REQUIRED is set (CI), where it fails.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, describe, expect, it } from 'vitest';

import { hunkDecision, proposedChange } from '../../src/approvals.ts';
import type { ApprovalDecision, ApprovalRequest } from '../../src/protocol.ts';
import { AgentSession, spawnServer } from '../../src/session.ts';
import { until } from './fakeServer.ts';

const repoRoot = join(import.meta.dirname, '..', '..', '..', '..');

function binary(): string | undefined {
  const candidates = [process.env.MANTHAN_BIN, join(repoRoot, 'target', 'debug', process.platform === 'win32' ? 'manthan.exe' : 'manthan')];
  return candidates.find((c): c is string => typeof c === 'string' && c !== '' && existsSync(c));
}

const chunk = (delta: object, finish: string | null = null) =>
  `data: ${JSON.stringify({ id: 'c', object: 'chat.completion.chunk', created: 1, model: 'tiny', choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`;
const usage = `data: ${JSON.stringify({ id: 'c', object: 'chat.completion.chunk', created: 1, model: 'tiny', choices: [], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })}\n\n`;
const text = (t: string) => `${chunk({ role: 'assistant', content: '' })}${t.split(/(?<= )/).map((w) => chunk({ content: w })).join('')}${chunk({}, 'stop')}${usage}data: [DONE]\n\n`;
const call = (id: string, name: string, args: object) =>
  `${chunk({ role: 'assistant', content: null })}${chunk({ tool_calls: [{ index: 0, id, type: 'function', function: { name, arguments: JSON.stringify(args) } }] })}${chunk({}, 'tool_calls')}${usage}data: [DONE]\n\n`;

async function mockModel(replies: string[]): Promise<{ server: Server; url: string }> {
  const server = createServer((req, res) => {
    req.resume();
    req.on('end', () => {
      const reply = replies.shift();
      if (req.method !== 'POST' || !req.url?.endsWith('/chat/completions') || reply === undefined) {
        res.writeHead(500, { 'content-type': 'application/json' }).end('{"error":{"message":"script ran out"}}');
        return;
      }
      res.writeHead(200, { 'content-type': 'text/event-stream' }).end(reply);
    });
  });
  // Loopback, port chosen by the OS.
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return { server, url: `http://127.0.0.1:${(server.address() as AddressInfo).port}` };
}

const LINES = Array.from({ length: 20 }, (_, i) => `line ${i + 1}`);
const ORIGINAL = `${LINES.join('\n')}\n`;
const WANTED = ORIGINAL.replace('line 2\n', 'LINE TWO\n').replace('line 19\n', 'LINE NINETEEN\n');

const bin = binary();
const cleanups: (() => void | Promise<void>)[] = [];
afterAll(async () => {
  for (const c of cleanups.reverse()) await c();
});

async function scenario(tool: 'write' | 'edit'): Promise<void> {
  expect(bin, 'a manthan binary (set MANTHAN_BIN)').toBeDefined();
  const input = tool === 'write' ? { path: 'notes.txt', content: WANTED } : { path: 'notes.txt', old_string: ORIGINAL, new_string: WANTED };
  const model = await mockModel([call('call_1', 'read', { path: 'notes.txt' }), call('call_2', tool, input), text('I changed two lines.')]);
  cleanups.push(() => new Promise<void>((r) => model.server.close(() => r())));
  const base = realpathSync(mkdtempSync(join(tmpdir(), 'manthan-vscode-e2e-')));
  cleanups.push(() => rmSync(base, { recursive: true, force: true }));
  const home = join(base, 'home');
  const repo = join(base, 'repo');
  mkdirSync(join(home, '.manthan'), { recursive: true });
  mkdirSync(join(repo, '.git'), { recursive: true });
  writeFileSync(join(repo, 'notes.txt'), ORIGINAL);
  // No `[app_server] enabled` here: the extension switches it on through the environment.
  writeFileSync(
    join(home, '.manthan', 'config.toml'),
    `model = { provider = "local", model = "tiny" }\n\n[providers.local]\nkind = "openai-compatible"\nbase_url = "${model.url}/v1"\nmax_retries = 0\nfirst_byte_timeout = 10\n\n[providers.local.models.tiny]\ncontext_window = 8192\nmax_output_tokens = 1024\ntool_calling = true\n\n[store]\nsync_transcripts = false\n`,
  );

  const approvals: ApprovalRequest[] = [];
  const diskAtApproval: string[] = [];
  const session = new AgentSession(
    {
      approve: async (request): Promise<ApprovalDecision> => {
        approvals.push(request);
        const d = request.prompt.detail;
        if (d.type !== 'file_change') return { type: 'allow_once' };
        const before = readFileSync(d.path, 'utf8');
        diskAtApproval.push(before);
        const change = proposedChange(request, before)!;
        expect(change.after).toBe(WANTED);
        expect(change.diff.hunks).toHaveLength(2);
        return hunkDecision(change, new Set([0]))!;
      },
      answer: async () => ({ type: 'cancel' }),
      changed: () => undefined,
      log: () => undefined,
      isFile: async (p) => existsSync(join(repo, p)),
    },
    () =>
      spawnServer(bin!, [], {
        cwd: repo,
        env: { PATH: process.env.PATH ?? '', HOME: home, MANTHAN_CLI_HOME: join(home, '.manthan'), NO_COLOR: '1', MANTHAN_CLI_APP_SERVER__ENABLED: 'true' },
      }),
    { cwd: repo, model: '', mode: 'default', clientInfo: { name: 'manthan-vscode-e2e', version: '0' } },
  );
  cleanups.push(() => session.stop());
  await session.start();
  expect(session.model.state.thread?.model).toBe('local/tiny');
  await session.send('Change lines 2 and 19 of @notes.txt.');
  await until(() => session.model.state.entries.some((e) => e.kind === 'assistant' && !e.streaming && e.text === 'I changed two lines.'), 'the end of the turn');
  await until(() => !session.model.state.running, 'the turn to end');

  expect(approvals.map((a) => a.prompt.tool)).toEqual([tool]);
  expect(diskAtApproval).toEqual([ORIGINAL]);
  expect(readFileSync(join(repo, 'notes.txt'), 'utf8')).toBe(ORIGINAL.replace('line 2\n', 'LINE TWO\n'));
  const s = session.model.state;
  expect(s.changes).toEqual([{ path: join(repo, 'notes.txt'), status: 'applied' }]);
  expect(s.entries.filter((e) => e.kind === 'tool').map((e) => (e.kind === 'tool' ? [e.tool, e.running] : []))).toEqual([
    ['read', false],
    [tool, false],
  ]);
  expect(s.usage.totalTokens).toBeGreaterThan(0);
}

describe.skipIf(!bin && !process.env.MANTHAN_E2E_REQUIRED)('against the real app-server', () => {
  it('streams a turn, shows a real diff and writes only the accepted hunk (write)', () => scenario('write'), 60_000);
  it('does the same for the edit tool', () => scenario('edit'), 60_000);
});
