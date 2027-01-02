// Integration tests that run inside VS Code (through @vscode/test-electron, see run.mjs), against
// the stand-in app-server in fake-manthan.mjs. A small runner: each test runs in order, and the
// suite fails if any does.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import * as vscode from 'vscode';

import type { ExtensionApi } from '../../src/extension.ts';
import { PROPOSED_SCHEME } from '../../src/ui/approvalUi.ts';

const EXTENSION_ID = 'manthan.manthan-vscode';
const tests: [string, () => Promise<void>][] = [];
const test = (name: string, fn: () => Promise<void>) => tests.push([name, fn]);

async function until(check: () => boolean, what: string, ms = 10_000): Promise<void> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (check()) return;
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error(`timed out waiting for ${what}`);
}

let api: ExtensionApi;

test('activates and registers every command it declares', async () => {
  const ext = vscode.extensions.getExtension<ExtensionApi>(EXTENSION_ID);
  assert.ok(ext, 'the extension is installed');
  api = await ext.activate();
  const declared = (ext.packageJSON.contributes.commands as { command: string }[]).map((c) => c.command);
  const registered = new Set(await vscode.commands.getCommands(true));
  for (const c of declared) assert.ok(registered.has(c), `${c} is registered`);
});

test('reads its settings with the declared defaults', async () => {
  const c = vscode.workspace.getConfiguration('manthan');
  assert.equal(c.get('mode'), 'default');
  assert.equal(c.get('approvals.openDiff'), true);
  assert.equal(c.get('context.maxDiagnostics'), 50);
  assert.ok(String(c.get('binaryPath')).endsWith('manthan'), 'the test settings point at the stand-in');
});

test('starts the agent from the setting and opens a conversation', async () => {
  await vscode.commands.executeCommand('manthan.openChat');
  await until(() => api.state()?.connection === 'ready' && api.state()?.thread !== undefined, 'the agent to start');
  assert.equal(api.state()?.thread?.model, 'stand-in/echo');
});

test('streams an answer into the chat', async () => {
  await api.send('hello there');
  await until(() => api.state()?.running === false && (api.state()?.entries.some((e) => e.kind === 'assistant' && e.text === 'You said: hello there') ?? false), 'the answer');
  assert.equal(api.state()?.usage.totalTokens, 15);
});

test('adds the selection as context', async () => {
  const folder = vscode.workspace.workspaceFolders?.[0]?.uri;
  assert.ok(folder);
  const doc = await vscode.workspace.openTextDocument(vscode.Uri.joinPath(folder, 'notes.txt'));
  const editor = await vscode.window.showTextDocument(doc);
  editor.selection = new vscode.Selection(0, 0, 1, 0);
  await vscode.commands.executeCommand('manthan.addSelection');
  await until(() => (api.state()?.attachments.length ?? 0) === 1, 'the attachment');
  assert.equal(api.state()?.attachments[0]?.label, 'notes.txt:1');
  await api.send('what is this');
  await until(() => api.state()?.entries.some((e) => e.kind === 'assistant' && e.text.includes('Selected in notes.txt')) ?? false, 'the answer with the selection');
});

test('shows a file change in the diff editor and accepts it from the editor title', async () => {
  const sending = api.send('please edit the notes');
  await until(() => (api.state()?.approvals.length ?? 0) === 1, 'the approval');
  await until(() => vscode.window.tabGroups.all.some((g) => g.tabs.some((t) => t.input instanceof vscode.TabInputTextDiff && t.input.modified.scheme === PROPOSED_SCHEME)), 'the diff editor');
  const tab = vscode.window.tabGroups.all.flatMap((g) => g.tabs).find((t) => t.input instanceof vscode.TabInputTextDiff && t.input.modified.scheme === PROPOSED_SCHEME);
  const proposed = await vscode.workspace.openTextDocument((tab?.input as vscode.TabInputTextDiff).modified);
  assert.equal(proposed.getText(), 'FIRST\nsecond\n');
  // Close the quick pick, then answer from the diff editor's title button.
  await vscode.commands.executeCommand('workbench.action.closeQuickOpen');
  await vscode.commands.executeCommand('manthan.acceptChange');
  await sending;
  await until(() => api.state()?.entries.some((e) => e.kind === 'notice' && e.text === 'decision: allow_once') ?? false, 'the decision to reach the agent');
  await until(() => !vscode.window.tabGroups.all.some((g) => g.tabs.some((t) => t.input instanceof vscode.TabInputTextDiff && t.input.modified.scheme === PROPOSED_SCHEME)), 'the diff editor to close');
});

test('the packaged manifest and the registered views agree', async () => {
  const ext = vscode.extensions.getExtension(EXTENSION_ID);
  assert.ok(ext);
  const pkg = JSON.parse(readFileSync(join(ext.extensionPath, 'package.json'), 'utf8'));
  assert.equal(pkg.contributes.views.manthan[0].id, 'manthan.chat');
});

/** Called by the VS Code test host. */
export async function run(): Promise<void> {
  const failures: string[] = [];
  for (const [name, fn] of tests) {
    try {
      await fn();
      console.log(`  ok   ${name}`);
    } catch (e) {
      failures.push(name);
      console.error(`  FAIL ${name}\n${e instanceof Error ? (e.stack ?? e.message) : String(e)}`);
    }
  }
  console.log(`${tests.length - failures.length} of ${tests.length} passed`);
  if (failures.length > 0) throw new Error(`${failures.length} integration test(s) failed`);
}
