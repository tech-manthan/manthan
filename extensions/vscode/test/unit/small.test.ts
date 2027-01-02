// The binary lookup, the status bar text, the webview message check and the page HTML.
import { join } from 'node:path';

import { describe, expect, it } from 'vitest';

import { binaryName, bundledPath, resolveBinary, targetOf, TARGETS } from '../../src/binary.ts';
import { ChatModel } from '../../src/state.ts';
import { compactNumber, statusView } from '../../src/status.ts';
import { chatHtml } from '../../src/webview/html.ts';
import { MAX_TEXT, parseFromWebview } from '../../src/webview/messages.ts';
import { TARGETS as PACK_TARGETS } from '../../scripts/pack.mjs';
import { id, thread } from './fakeServer.ts';

describe('binary', () => {
  const root = join('ext');
  const exists = (...paths: string[]) => async (p: string) => paths.includes(p);

  it('prefers the setting, then the bundled binary, then PATH', async () => {
    const bundled = bundledPath(root, 'linux');
    expect(await resolveBinary({ setting: ' /opt/m ', extensionRoot: root, platform: 'linux', isExecutable: exists('/opt/m', bundled) })).toEqual({ command: '/opt/m', source: 'setting' });
    expect(await resolveBinary({ setting: '', extensionRoot: root, platform: 'linux', isExecutable: exists(bundled) })).toEqual({ command: bundled, source: 'bundled' });
    expect(await resolveBinary({ setting: '', extensionRoot: root, platform: 'win32', isExecutable: exists() })).toEqual({ command: 'manthan.exe', source: 'path' });
  });

  it('fails when the setting names no executable', async () => {
    await expect(resolveBinary({ setting: '/nope', extensionRoot: root, platform: 'darwin', isExecutable: exists() })).rejects.toThrow(/manthan.binaryPath/);
  });

  it('names targets and binaries, the same as the packaging script', () => {
    expect(targetOf('darwin', 'arm64')).toBe('darwin-arm64');
    expect(targetOf('linux', 'arm')).toBe('linux-armhf');
    expect(targetOf('linux', 'x64', true)).toBe('alpine-x64');
    expect(targetOf('sunos', 'x64')).toBeUndefined();
    expect(binaryName('win32')).toBe('manthan.exe');
    expect(bundledPath(root, 'darwin')).toBe(join('ext', 'bin', 'manthan'));
    expect(Object.keys(PACK_TARGETS).sort()).toEqual([...TARGETS].sort());
    for (const t of TARGETS) expect(PACK_TARGETS[t as keyof typeof PACK_TARGETS]).toBe(binaryName(t.split('-')[0] as string));
  });
});

describe('status bar', () => {
  it('formats numbers', () => {
    expect([compactNumber(999), compactNumber(1234), compactNumber(12_345), compactNumber(2_000_000), compactNumber(1_250_000)]).toEqual(['999', '1.2k', '12k', '2M', '1.3M']);
  });

  it('shows starting, failed and ready states', () => {
    const m = new ChatModel();
    expect(statusView(m.state).text).toContain('loading');
    m.setConnection('failed', 'no binary');
    expect(statusView(m.state)).toMatchObject({ tooltip: 'no binary', warning: true });
    m.setConnection('ready');
    m.open(thread({ mode: 'accept-edits' }));
    expect(statusView(m.state).text).toBe('$(hubot) test-model Accept edits');
    m.apply({ thread_id: id('thr', 1), seq: 1, at: 1, event: { type: 'token_usage', turn_id: 't', last: { input_tokens: 1, output_tokens: 1 }, turn_total: { input_tokens: 1, output_tokens: 1 }, context: { used_tokens: 2048, limit_tokens: 8192, exact: false } } });
    const v = statusView(m.state);
    expect(v.text).toBe('$(hubot) test-model Accept edits 2k/8.2k (25%)');
    expect(v.tooltip).toContain('(estimate)');
    m.approvalAsked({ approval_id: id('apr', 1), call_id: 'c', thread_id: id('thr', 1), turn_id: 't', prompt: { tool: 'bash', kind: 'execute', target: { type: 'none' }, summary: 's', reason: 'r', detail: { type: 'fetch', url: 'u' } } });
    expect(statusView(m.state)).toMatchObject({ warning: true });
    expect(statusView(m.state).text.startsWith('$(bell-dot)')).toBe(true);
  });
});

describe('webview messages', () => {
  it('accepts the messages the page sends', () => {
    expect(parseFromWebview({ type: 'ready' })).toEqual({ type: 'ready' });
    expect(parseFromWebview({ type: 'send', text: 'hi' })).toEqual({ type: 'send', text: 'hi' });
    expect(parseFromWebview({ type: 'setMode', mode: 'plan' })).toEqual({ type: 'setMode', mode: 'plan' });
    expect(parseFromWebview({ type: 'attach', what: 'terminal' })).toEqual({ type: 'attach', what: 'terminal' });
    expect(parseFromWebview({ type: 'approval', approvalId: 'a', choice: 'open' })).toEqual({ type: 'approval', approvalId: 'a', choice: 'open' });
    expect(parseFromWebview({ type: 'openChange', path: '/w/a' })).toEqual({ type: 'openChange', path: '/w/a' });
    expect(parseFromWebview({ type: 'question', id: 'q' })).toEqual({ type: 'question', id: 'q' });
  });

  it('refuses anything else', () => {
    for (const bad of [null, [], 'send', { type: 1 }, { type: 'nope' }, { type: 'send' }, { type: 'send', text: 'x'.repeat(MAX_TEXT + 1) }, { type: 'setMode', mode: 'root' }, { type: 'attach', what: 'disk' }, { type: 'approval', approvalId: 'a', choice: 'allow_always' }, { type: 'openFile', path: '' }, { type: 'mentionQuery', query: 5 }]) {
      expect(parseFromWebview(bad)).toBeUndefined();
    }
  });
});

describe('page', () => {
  it('allows only the bundled script (by nonce) and stylesheet', () => {
    const html = chatHtml({ cspSource: 'vscode-resource:', nonce: 'N0nce', script: 'vscode-resource:/dist/webview.js', style: 'vscode-resource:/media/chat.css' });
    expect(html).toContain("default-src 'none'; style-src vscode-resource:; font-src vscode-resource:; img-src vscode-resource: data:; script-src 'nonce-N0nce'");
    expect(html).toContain('<script nonce="N0nce" src="vscode-resource:/dist/webview.js"></script>');
    expect(html).not.toMatch(/<style|style=|unsafe-inline|unsafe-eval/);
  });
});
