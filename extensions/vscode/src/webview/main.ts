// The chat webview: renders the state the extension posts and sends the user's actions back.

import type { FromWebview, ToWebview } from './messages.ts';
import type { ViewState } from '../state.ts';
import { approvalCard, attachmentsNode, changesNode, connectionNode, el, EntryList, headerNode, questionCard, todosNode } from './render.ts';

/** What the page needs from its host (VS Code's `acquireVsCodeApi()`, or a test double). */
export interface Host {
  postMessage(message: FromWebview): void;
  getState(): unknown;
  setState(state: unknown): void;
}

/** The `@` word the caret is in, if any: its start offset and text after `@`. */
export function mentionAt(text: string, caret: number): { start: number; query: string } | undefined {
  const before = text.slice(0, caret);
  const m = /(^|\s)@([^\s@]*)$/.exec(before);
  if (!m) return undefined;
  const query = m[2] ?? '';
  return { start: caret - query.length - 1, query };
}

/** Replaces the `@query` at `start` with `@path ` and returns the new text and caret. */
export function insertMention(text: string, start: number, caret: number, path: string): { text: string; caret: number } {
  const quoted = `@${path} `;
  const out = text.slice(0, start) + quoted + text.slice(caret);
  return { text: out, caret: start + quoted.length };
}

/** Builds the page inside `root` and returns a function that handles the host's messages. */
export function mount(doc: Document, root: HTMLElement, host: Host): (message: ToWebview) => void {
  const saved = host.getState() as { draft?: string } | undefined;
  const top = el(doc, 'div', { class: 'top' });
  const banner = el(doc, 'div', { class: 'banner-slot' });
  const transcript = el(doc, 'main', { class: 'transcript', 'aria-live': 'polite' });
  const entries = el(doc, 'div', { class: 'entries' });
  const empty = el(doc, 'div', { class: 'empty' }, el(doc, 'p', {}, 'Ask Manthan to explain, change or test your code.'), el(doc, 'p', { class: 'hint' }, 'Type @ to mention a file. Add the selection, problems or terminal output with the buttons below.'));
  transcript.append(empty, entries);
  const side = el(doc, 'div', { class: 'side' });
  const cards = el(doc, 'div', { class: 'cards' });
  const chips = el(doc, 'div', { class: 'chips-slot' });
  const input = el(doc, 'textarea', { rows: '3', placeholder: 'Message Manthan (Enter to send, Shift+Enter for a new line)', 'aria-label': 'Message' }) as HTMLTextAreaElement;
  input.value = saved?.draft ?? '';
  const popup = el(doc, 'ul', { class: 'mentions', role: 'listbox', hidden: '' });
  const send = el(doc, 'button', { class: 'primary send', 'data-action': 'send', title: 'Send' }, 'Send') as HTMLButtonElement;
  const tools = el(
    doc,
    'div',
    { class: 'tools' },
    el(doc, 'button', { 'data-action': 'attach', 'data-what': 'selection', title: 'Add the editor selection' }, 'Selection'),
    el(doc, 'button', { 'data-action': 'attach', 'data-what': 'file', title: 'Add the current file' }, 'File'),
    el(doc, 'button', { 'data-action': 'attach', 'data-what': 'diagnostics', title: 'Add the problems the editor reports' }, 'Problems'),
    el(doc, 'button', { 'data-action': 'attach', 'data-what': 'terminal', title: 'Add the last terminal command and its output' }, 'Terminal'),
  );
  const composer = el(doc, 'footer', { class: 'composer' }, chips, el(doc, 'div', { class: 'field' }, input, popup), el(doc, 'div', { class: 'row' }, tools, send));
  root.append(top, banner, transcript, side, cards, composer);

  const list = new EntryList(doc, entries);
  let state: ViewState | undefined;
  let mentionStart = -1;
  let mentionItems: string[] = [];
  let mentionIndex = 0;

  const post = (m: FromWebview) => host.postMessage(m);

  const closePopup = () => {
    popup.setAttribute('hidden', '');
    mentionStart = -1;
    mentionItems = [];
  };

  const drawPopup = () => {
    popup.replaceChildren(
      ...mentionItems.map((p, i) => el(doc, 'li', { role: 'option', 'data-path': p, class: i === mentionIndex ? 'active' : undefined, 'aria-selected': i === mentionIndex ? 'true' : 'false' }, p)),
    );
    if (mentionItems.length > 0) popup.removeAttribute('hidden');
    else popup.setAttribute('hidden', '');
  };

  const choose = (path: string) => {
    const caret = input.selectionStart ?? input.value.length;
    const r = insertMention(input.value, mentionStart, caret, path);
    input.value = r.text;
    input.setSelectionRange(r.caret, r.caret);
    closePopup();
    host.setState({ draft: input.value });
    input.focus();
  };

  const submit = () => {
    const text = input.value;
    if (text.trim() === '' && (state?.attachments.length ?? 0) === 0) return;
    if (state?.connection !== 'ready') return;
    post({ type: 'send', text });
    input.value = '';
    host.setState({ draft: '' });
    closePopup();
  };

  const render = (s: ViewState) => {
    const stick = transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight < 40;
    top.replaceChildren(headerNode(doc, s));
    banner.replaceChildren(...[connectionNode(doc, s)].filter((n): n is HTMLElement => n !== undefined));
    list.update(s.entries);
    empty.hidden = s.entries.length > 0;
    side.replaceChildren(...[todosNode(doc, s.todos), changesNode(doc, s.changes, s.thread?.cwd)].filter((n): n is HTMLElement => n !== undefined));
    cards.replaceChildren(...s.approvals.map((a) => approvalCard(doc, a)), ...s.questions.map((q) => questionCard(doc, q)));
    chips.replaceChildren(attachmentsNode(doc, s.attachments));
    send.textContent = s.running ? 'Stop' : 'Send';
    send.dataset.action = s.running && input.value.trim() === '' ? 'interrupt' : 'send';
    send.title = send.dataset.action === 'interrupt' ? 'Stop the running turn' : s.running ? 'Add this to the running turn' : 'Send';
    if (s.running && input.value.trim() !== '') send.textContent = 'Steer';
    send.disabled = s.connection !== 'ready';
    if (stick) transcript.scrollTop = transcript.scrollHeight;
  };

  root.addEventListener('click', (ev) => {
    const target = (ev.target as HTMLElement | null)?.closest<HTMLElement>('[data-action], li[data-path]');
    if (!target) return;
    if (target.tagName === 'LI' && target.dataset.path) {
      choose(target.dataset.path);
      return;
    }
    const d = target.dataset;
    switch (d.action) {
      case 'send':
        submit();
        break;
      case 'interrupt':
        post({ type: 'interrupt' });
        break;
      case 'attach':
        if (d.what === 'selection' || d.what === 'file' || d.what === 'diagnostics' || d.what === 'terminal') post({ type: 'attach', what: d.what });
        break;
      case 'removeAttachment':
        if (d.id) post({ type: 'removeAttachment', id: d.id });
        break;
      case 'approval':
        if (d.approval && (d.choice === 'allow_once' || d.choice === 'deny' || d.choice === 'open')) post({ type: 'approval', approvalId: d.approval, choice: d.choice });
        break;
      case 'question':
        if (d.id) post({ type: 'question', id: d.id });
        break;
      case 'openChange':
        if (d.path) post({ type: 'openChange', path: d.path });
        break;
      case 'restart':
      case 'login':
      case 'showLog':
        post({ type: d.action });
        break;
      default:
        break;
    }
  });

  root.addEventListener('change', (ev) => {
    const t = ev.target as HTMLSelectElement | null;
    if (t?.dataset.action === 'setMode') {
      const mode = t.value;
      if (mode === 'plan' || mode === 'default' || mode === 'accept-edits' || mode === 'auto' || mode === 'bypass') post({ type: 'setMode', mode });
    }
  });

  input.addEventListener('keydown', (ev) => {
    if (!popup.hasAttribute('hidden') && mentionItems.length > 0) {
      if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
        ev.preventDefault();
        mentionIndex = (mentionIndex + (ev.key === 'ArrowDown' ? 1 : mentionItems.length - 1)) % mentionItems.length;
        drawPopup();
        return;
      }
      if (ev.key === 'Enter' || ev.key === 'Tab') {
        ev.preventDefault();
        const p = mentionItems[mentionIndex];
        if (p) choose(p);
        return;
      }
      if (ev.key === 'Escape') {
        ev.preventDefault();
        closePopup();
        return;
      }
    }
    if (ev.key === 'Enter' && !ev.shiftKey && !ev.isComposing) {
      ev.preventDefault();
      submit();
    } else if (ev.key === 'Escape' && state?.running) {
      post({ type: 'interrupt' });
    }
  });

  input.addEventListener('input', () => {
    host.setState({ draft: input.value });
    const at = mentionAt(input.value, input.selectionStart ?? input.value.length);
    if (at) {
      mentionStart = at.start;
      post({ type: 'mentionQuery', query: at.query });
    } else closePopup();
    if (state) render(state);
  });

  return (message: ToWebview) => {
    switch (message.type) {
      case 'state':
        state = message.state;
        render(message.state);
        break;
      case 'mentions': {
        const at = mentionAt(input.value, input.selectionStart ?? input.value.length);
        if (!at || at.query !== message.query) return;
        mentionStart = at.start;
        mentionItems = message.items;
        mentionIndex = 0;
        drawPopup();
        break;
      }
      case 'focus':
        input.focus();
        break;
      case 'insert': {
        const caret = input.selectionStart ?? input.value.length;
        input.value = input.value.slice(0, caret) + message.text + input.value.slice(caret);
        host.setState({ draft: input.value });
        input.focus();
        break;
      }
      default:
        break;
    }
  };
}

declare function acquireVsCodeApi(): Host;

// In the webview (not under tests): connect to VS Code.
if (typeof acquireVsCodeApi === 'function') {
  const host = acquireVsCodeApi();
  const root = document.getElementById('app');
  if (root) {
    const handle = mount(document, root, host);
    window.addEventListener('message', (ev: MessageEvent<ToWebview>) => handle(ev.data));
    host.postMessage({ type: 'ready' });
  }
}
