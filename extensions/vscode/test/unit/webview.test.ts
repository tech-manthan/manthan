// @vitest-environment happy-dom
import { beforeEach, describe, expect, it } from 'vitest';

import type { ApprovalRequest } from '../../src/protocol.ts';
import { ChatModel, type ViewState } from '../../src/state.ts';
import { insertMention, mentionAt, mount, type Host } from '../../src/webview/main.ts';
import type { FromWebview, ToWebview } from '../../src/webview/messages.ts';
import { EntryList, markdown } from '../../src/webview/render.ts';
import { id, thread } from './fakeServer.ts';

let posted: FromWebview[];
let saved: unknown;
let handle: (m: ToWebview) => void;
let root: HTMLElement;

function host(): Host {
  return { postMessage: (m) => posted.push(m), getState: () => saved, setState: (s) => (saved = s) };
}

function ready(overrides: Partial<ViewState> = {}): ViewState {
  const m = new ChatModel();
  m.setConnection('ready');
  m.open(thread({ title: 'Fix the parser' }));
  return { ...m.state, ...overrides };
}

const textarea = () => root.querySelector('textarea') as HTMLTextAreaElement;
const button = (selector: string) => root.querySelector(selector) as HTMLButtonElement;

beforeEach(() => {
  document.body.replaceChildren();
  root = document.createElement('div');
  document.body.append(root);
  posted = [];
  saved = undefined;
  handle = mount(document, root, host());
});

describe('chat page', () => {
  it('renders the header, the transcript and the empty hint', () => {
    handle({ type: 'state', state: ready() });
    expect(root.querySelector('header .title')?.textContent).toBe('Fix the parser');
    expect(root.querySelector('header .model')?.textContent).toBe('local/test-model');
    expect((root.querySelector('select') as HTMLSelectElement).value).toBe('default');
    expect((root.querySelector('.empty') as HTMLElement).hidden).toBe(false);
  });

  it('shows model text as text, never as HTML', () => {
    const state = ready({ entries: [{ kind: 'assistant', id: 'a', text: 'Hi <img src=x onerror="alert(1)"> **bold** `code`\n\n```js\n<b>x</b>\n```', streaming: false }] });
    handle({ type: 'state', state });
    const entry = root.querySelector('.entry.assistant') as HTMLElement;
    expect(entry.querySelector('img')).toBeNull();
    expect(entry.querySelector('b')).toBeNull();
    expect(entry.querySelector('strong')?.textContent).toBe('bold');
    expect(entry.querySelector('pre.code')?.textContent).toBe('<b>x</b>');
    expect(entry.textContent).toContain('<img src=x onerror="alert(1)">');
  });

  it('keeps only safe links', () => {
    const nodes = markdown(document, '[ok](https://example.org) [bad](javascript:alert(1))');
    const p = nodes[0] as HTMLElement;
    const links = p.querySelectorAll('a');
    expect(links).toHaveLength(1);
    expect(links[0]?.getAttribute('href')).toBe('https://example.org');
    expect(p.textContent).toContain('bad');
  });

  it('sends on Enter and keeps Shift+Enter for new lines', () => {
    handle({ type: 'state', state: ready() });
    const t = textarea();
    t.value = 'run the tests';
    t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true }));
    expect(posted).toEqual([]);
    t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    expect(posted).toEqual([{ type: 'send', text: 'run the tests' }]);
    expect(t.value).toBe('');
    expect(saved).toEqual({ draft: '' });
  });

  it('does not send while disconnected or empty', () => {
    handle({ type: 'state', state: { ...ready(), connection: 'starting' } });
    textarea().value = 'x';
    button('button.send').click();
    handle({ type: 'state', state: ready() });
    textarea().value = '   ';
    textarea().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    expect(posted).toEqual([]);
  });

  it('turns the send button into stop while a turn runs', () => {
    handle({ type: 'state', state: ready({ running: true }) });
    const send = button('button.send');
    expect(send.textContent).toBe('Stop');
    send.click();
    expect(posted).toEqual([{ type: 'interrupt' }]);
  });

  it('shows the failure banner with its actions', () => {
    handle({ type: 'state', state: { ...ready(), connection: 'failed', problem: 'The manthan binary was not found.' } });
    expect(root.querySelector('.banner.failed')?.textContent).toContain('binary was not found');
    button('[data-action="restart"]').click();
    button('[data-action="login"]').click();
    button('[data-action="showLog"]').click();
    expect(posted.map((p) => p.type)).toEqual(['restart', 'login', 'showLog']);
  });

  it('shows approval cards and sends the quick answers', () => {
    const a: ApprovalRequest = {
      approval_id: id('apr', 1),
      call_id: 'c',
      thread_id: id('thr', 1),
      turn_id: 't',
      prompt: { tool: 'edit', kind: 'edit', target: { type: 'none' }, summary: 'Edit src/a.rs', reason: 'asks', detail: { type: 'file_change', path: '/work/demo/src/a.rs', diff: '' } },
    };
    handle({ type: 'state', state: ready({ approvals: [a] }) });
    const card = root.querySelector('.approval-card') as HTMLElement;
    expect(card.textContent).toContain('Edit src/a.rs');
    expect(card.querySelector('[data-choice="open"]')?.textContent).toBe('Review…');
    (card.querySelector('[data-choice="allow_once"]') as HTMLButtonElement).click();
    (card.querySelector('[data-choice="deny"]') as HTMLButtonElement).click();
    expect(posted).toEqual([
      { type: 'approval', approvalId: a.approval_id, choice: 'allow_once' },
      { type: 'approval', approvalId: a.approval_id, choice: 'deny' },
    ]);
  });

  it('lists todos, changed files and attachments', () => {
    handle({
      type: 'state',
      state: ready({
        todos: [{ content: 'Write the test', status: 'completed' }, { content: 'Fix it', status: 'in_progress' }],
        changes: [{ path: '/work/demo/src/a.rs', status: 'applied' }],
        attachments: [{ id: 'att-1', kind: 'selection', label: 'src/a.rs:1-3', value: 'x' }],
      }),
    });
    expect(root.querySelector('.todos summary')?.textContent).toBe('Plan 1/2');
    const change = button('[data-action="openChange"]');
    expect(change.textContent).toBe('src/a.rs');
    change.click();
    button('[data-action="removeAttachment"]').click();
    expect(posted).toEqual([
      { type: 'openChange', path: '/work/demo/src/a.rs' },
      { type: 'removeAttachment', id: 'att-1' },
    ]);
  });

  it('attach buttons and the mode picker post their messages', () => {
    handle({ type: 'state', state: ready() });
    for (const what of ['selection', 'file', 'diagnostics', 'terminal']) button(`[data-what="${what}"]`).click();
    const select = root.querySelector('select') as HTMLSelectElement;
    select.value = 'plan';
    select.dispatchEvent(new Event('change', { bubbles: true }));
    expect(posted).toEqual([
      { type: 'attach', what: 'selection' },
      { type: 'attach', what: 'file' },
      { type: 'attach', what: 'diagnostics' },
      { type: 'attach', what: 'terminal' },
      { type: 'setMode', mode: 'plan' },
    ]);
  });

  it('completes @mentions from the extension', () => {
    handle({ type: 'state', state: ready() });
    const t = textarea();
    t.value = 'look at @ma';
    t.setSelectionRange(11, 11);
    t.dispatchEvent(new Event('input', { bubbles: true }));
    expect(posted.at(-1)).toEqual({ type: 'mentionQuery', query: 'ma' });
    handle({ type: 'mentions', query: 'ma', items: ['src/main.rs', 'Makefile'] });
    const items = root.querySelectorAll('.mentions li');
    expect([...items].map((i) => i.textContent)).toEqual(['src/main.rs', 'Makefile']);
    t.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    expect(t.value).toBe('look at @Makefile ');
    expect(root.querySelector('.mentions')?.hasAttribute('hidden')).toBe(true);
    // Enter picked the file; it did not send.
    expect(posted.some((p) => p.type === 'send')).toBe(false);
  });

  it('ignores stale mention results', () => {
    handle({ type: 'state', state: ready() });
    const t = textarea();
    t.value = '@abc';
    t.setSelectionRange(4, 4);
    handle({ type: 'mentions', query: 'ab', items: ['x'] });
    expect(root.querySelector('.mentions')?.hasAttribute('hidden')).toBe(true);
  });

  it('restores the draft and inserts text', () => {
    saved = { draft: 'half written' };
    root.replaceChildren();
    handle = mount(document, root, host());
    expect(textarea().value).toBe('half written');
    textarea().setSelectionRange(0, 0);
    handle({ type: 'insert', text: '> ' });
    expect(textarea().value).toBe('> half written');
  });
});

describe('EntryList', () => {
  it('keeps unchanged nodes and replaces changed ones in order', () => {
    const list = document.createElement('div');
    const entries = new EntryList(document, list);
    entries.update([
      { kind: 'user', id: 'u', text: 'hi', mentions: [] },
      { kind: 'assistant', id: 'a', text: 'Hel', streaming: true },
    ]);
    const first = list.children[0];
    const second = list.children[1];
    entries.update([
      { kind: 'user', id: 'u', text: 'hi', mentions: [] },
      { kind: 'assistant', id: 'a', text: 'Hello', streaming: false },
      { kind: 'notice', id: 'n', text: 'Stopped.', tone: 'info' },
    ]);
    expect(list.children).toHaveLength(3);
    expect(list.children[0]).toBe(first);
    expect(list.children[1]).not.toBe(second);
    expect(list.children[1]?.textContent).toBe('Hello');
    entries.update([{ kind: 'notice', id: 'n', text: 'Stopped.', tone: 'info' }]);
    expect([...list.children].map((c) => c.textContent)).toEqual(['Stopped.']);
  });

  it('keeps a tool entry open once the user opened it', () => {
    const list = document.createElement('div');
    const entries = new EntryList(document, list);
    const tool = { kind: 'tool' as const, id: 't', callId: 'c', tool: 'bash', summary: 'ls', output: 'a', isError: false, running: false };
    entries.update([tool]);
    (list.children[0] as HTMLDetailsElement).open = true;
    entries.update([{ ...tool, output: 'a\nb' }]);
    expect((list.children[0] as HTMLDetailsElement).open).toBe(true);
  });
});

describe('mention helpers', () => {
  it('finds the @ word at the caret', () => {
    expect(mentionAt('see @src/ma', 11)).toEqual({ start: 4, query: 'src/ma' });
    expect(mentionAt('@', 1)).toEqual({ start: 0, query: '' });
    expect(mentionAt('mail a@b', 8)).toBeUndefined();
    expect(mentionAt('@done now', 9)).toBeUndefined();
  });

  it('inserts the chosen path', () => {
    expect(insertMention('see @ma and', 4, 7, 'src/main.rs')).toEqual({ text: 'see @src/main.rs  and', caret: 17 });
  });
});
