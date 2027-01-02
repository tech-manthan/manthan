// DOM for the chat webview, built with createElement and textContent only: nothing from the
// model or a file is ever parsed as HTML. The Markdown parser is the web chat's.

import { parse, safeHref, type Block, type Inline } from '../../../../web/chat/src/lib/markdown.ts';
import type { ApprovalRequest, InputRequest, TodoItem } from '../protocol.ts';
import type { Attachment, ChangedFile, Entry, ViewState } from '../state.ts';
import { compactNumber, MODE_LABELS } from '../status.ts';

type Attrs = Record<string, string | undefined>;

/** `el(doc, 'div', {class: 'x'}, child, 'text')`. */
export function el(doc: Document, tag: string, attrs: Attrs = {}, ...children: (Node | string | undefined | false)[]): HTMLElement {
  const node = doc.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) if (v !== undefined) node.setAttribute(k, v);
  for (const c of children) {
    if (c === undefined || c === false) continue;
    node.append(typeof c === 'string' ? doc.createTextNode(c) : c);
  }
  return node;
}

function inlines(doc: Document, items: Inline[]): Node[] {
  return items.map((i): Node => {
    switch (i.t) {
      case 'text':
        return doc.createTextNode(i.v);
      case 'code':
        return el(doc, 'code', {}, i.v);
      case 'strong':
        return el(doc, 'strong', {}, ...inlines(doc, i.c));
      case 'em':
        return el(doc, 'em', {}, ...inlines(doc, i.c));
      case 'br':
        return el(doc, 'br');
      case 'link': {
        const href = safeHref(i.href);
        return href ? el(doc, 'a', { href, title: href }, ...inlines(doc, i.c)) : el(doc, 'span', {}, ...inlines(doc, i.c));
      }
      default:
        return doc.createTextNode('');
    }
  });
}

function blocks(doc: Document, list: Block[]): Node[] {
  return list.map((b): Node => {
    switch (b.t) {
      case 'p':
        return el(doc, 'p', {}, ...inlines(doc, b.c));
      case 'h':
        return el(doc, `h${b.level + 2 > 6 ? 6 : b.level + 2}`, {}, ...inlines(doc, b.c));
      case 'code': {
        const pre = el(doc, 'pre', { class: 'code', 'data-lang': b.lang || undefined }, el(doc, 'code', {}, b.v));
        return pre;
      }
      case 'ul':
        return el(doc, 'ul', {}, ...b.items.map((it) => el(doc, 'li', {}, ...inlines(doc, it))));
      case 'ol':
        return el(doc, 'ol', { start: String(b.start) }, ...b.items.map((it) => el(doc, 'li', {}, ...inlines(doc, it))));
      case 'quote':
        return el(doc, 'blockquote', {}, ...blocks(doc, b.c));
      case 'table':
        return el(
          doc,
          'table',
          {},
          el(doc, 'thead', {}, el(doc, 'tr', {}, ...b.head.map((c) => el(doc, 'th', {}, ...inlines(doc, c))))),
          el(doc, 'tbody', {}, ...b.rows.map((r) => el(doc, 'tr', {}, ...r.map((c) => el(doc, 'td', {}, ...inlines(doc, c)))))),
        );
      case 'hr':
        return el(doc, 'hr');
      default:
        return doc.createTextNode('');
    }
  });
}

/** Markdown text as DOM nodes. */
export function markdown(doc: Document, text: string): Node[] {
  return blocks(doc, parse(text));
}

const TOOL_ICONS: Record<string, string> = { bash: '$', read: '≡', write: '+', edit: '±', grep: '⌕', glob: '⌕', web_fetch: '↗', todo: '☐' };

/** One transcript entry. */
export function entryNode(doc: Document, e: Entry): HTMLElement {
  switch (e.kind) {
    case 'user':
      return el(doc, 'div', { class: 'entry user', 'data-id': e.id }, el(doc, 'div', { class: 'bubble' }, e.text));
    case 'assistant':
      return el(doc, 'div', { class: `entry assistant${e.streaming ? ' streaming' : ''}`, 'data-id': e.id }, ...markdown(doc, e.text));
    case 'reasoning': {
      const d = el(doc, 'details', { class: 'entry reasoning', 'data-id': e.id }, el(doc, 'summary', {}, e.streaming ? 'Thinking…' : 'Thought'), el(doc, 'div', { class: 'text' }, e.text));
      if (e.streaming) d.setAttribute('open', '');
      return d;
    }
    case 'tool': {
      const status = e.running ? 'running' : e.isError ? 'failed' : 'done';
      const head = el(
        doc,
        'summary',
        {},
        el(doc, 'span', { class: 'icon' }, TOOL_ICONS[e.tool] ?? '•'),
        el(doc, 'span', { class: 'name' }, e.tool),
        el(doc, 'span', { class: 'what' }, e.summary),
        el(doc, 'span', { class: `state ${status}` }, e.running ? 'running' : e.isError ? 'failed' : e.durationMs !== undefined ? `${(e.durationMs / 1000).toFixed(1)}s` : 'done'),
      );
      const d = el(doc, 'details', { class: `entry tool ${status}`, 'data-id': e.id }, head, e.output ? el(doc, 'pre', { class: 'output' }, e.output) : undefined);
      if (e.running && e.output) d.setAttribute('open', '');
      return d;
    }
    case 'approval':
      return el(doc, 'div', { class: 'entry approval', 'data-id': e.id }, el(doc, 'span', { class: 'label' }, `Asked: ${e.summary}`), el(doc, 'span', { class: 'decision' }, e.decision ?? 'waiting'));
    case 'error':
      return el(doc, 'div', { class: 'entry error', 'data-id': e.id, role: 'alert' }, e.message);
    case 'notice':
      return el(doc, 'div', { class: `entry notice ${e.tone}`, 'data-id': e.id }, e.text);
    case 'summary':
      return el(doc, 'details', { class: 'entry summary', 'data-id': e.id }, el(doc, 'summary', {}, 'Earlier conversation (summarised)'), el(doc, 'div', { class: 'text' }, e.text));
    default:
      return el(doc, 'div');
  }
}

/** A card for a waiting approval, with quick buttons. */
export function approvalCard(doc: Document, a: ApprovalRequest): HTMLElement {
  const d = a.prompt.detail;
  const what = d.type === 'command' ? `$ ${d.command}` : d.type === 'fetch' ? d.url : d.type === 'file_change' ? d.path : '';
  return el(
    doc,
    'div',
    { class: 'card approval-card', 'data-approval': a.approval_id },
    el(doc, 'div', { class: 'title' }, a.prompt.summary),
    what ? el(doc, 'code', { class: 'what' }, what) : undefined,
    el(doc, 'div', { class: 'reason' }, a.prompt.reason),
    el(
      doc,
      'div',
      { class: 'buttons' },
      el(doc, 'button', { 'data-action': 'approval', 'data-choice': 'allow_once', 'data-approval': a.approval_id, class: 'primary' }, 'Allow'),
      el(doc, 'button', { 'data-action': 'approval', 'data-choice': 'deny', 'data-approval': a.approval_id }, 'Deny'),
      el(doc, 'button', { 'data-action': 'approval', 'data-choice': 'open', 'data-approval': a.approval_id }, d.type === 'file_change' ? 'Review…' : 'More…'),
    ),
  );
}

/** A card for a waiting question. */
export function questionCard(doc: Document, q: InputRequest): HTMLElement {
  return el(
    doc,
    'div',
    { class: 'card question-card' },
    el(doc, 'div', { class: 'title' }, q.message),
    el(doc, 'div', { class: 'buttons' }, el(doc, 'button', { 'data-action': 'question', 'data-id': q.id, class: 'primary' }, 'Answer…')),
  );
}

/** The plan list. */
export function todosNode(doc: Document, todos: TodoItem[]): HTMLElement | undefined {
  if (todos.length === 0) return undefined;
  const mark = { pending: '○', in_progress: '◐', completed: '●' } as const;
  const done = todos.filter((t) => t.status === 'completed').length;
  return el(
    doc,
    'details',
    { class: 'todos', open: '' },
    el(doc, 'summary', {}, `Plan ${done}/${todos.length}`),
    el(doc, 'ul', {}, ...todos.map((t) => el(doc, 'li', { class: t.status }, el(doc, 'span', { class: 'mark' }, mark[t.status] ?? '○'), t.content))),
  );
}

/** The files changed in this conversation. */
export function changesNode(doc: Document, changes: ChangedFile[], cwd: string | undefined): HTMLElement | undefined {
  if (changes.length === 0) return undefined;
  const short = (p: string) => (cwd && p.startsWith(cwd) ? p.slice(cwd.length).replace(/^[/\\]/, '') : p);
  return el(
    doc,
    'details',
    { class: 'changes', open: '' },
    el(doc, 'summary', {}, `Changed files (${changes.length})`),
    el(
      doc,
      'ul',
      {},
      ...changes.map((c) =>
        el(doc, 'li', { class: c.status }, el(doc, 'button', { class: 'link', 'data-action': 'openChange', 'data-path': c.path, title: c.path }, short(c.path)), el(doc, 'span', { class: 'status' }, c.status)),
      ),
    ),
  );
}

/** The chips of pending attachments. */
export function attachmentsNode(doc: Document, list: Attachment[]): HTMLElement {
  return el(
    doc,
    'div',
    { class: 'chips' },
    ...list.map((a) =>
      el(doc, 'span', { class: `chip ${a.kind}`, title: a.kind === 'file' ? a.value : a.label }, a.label, el(doc, 'button', { class: 'x', 'data-action': 'removeAttachment', 'data-id': a.id, 'aria-label': `Remove ${a.label}` }, '×')),
    ),
  );
}

/** The header line: title, model, mode picker, context meter. */
export function headerNode(doc: Document, s: ViewState): HTMLElement {
  const t = s.thread;
  const select = el(doc, 'select', { 'data-action': 'setMode', 'aria-label': 'Permission mode', title: 'Permission mode' });
  for (const [mode, label] of Object.entries(MODE_LABELS)) {
    const o = el(doc, 'option', { value: mode }, label) as HTMLOptionElement;
    if (t?.mode === mode) o.selected = true;
    select.append(o);
  }
  if (!t) select.setAttribute('disabled', '');
  const ctx = s.usage.context;
  const meter =
    ctx && ctx.limit_tokens > 0
      ? el(doc, 'span', { class: 'meter', title: `${ctx.used_tokens} of ${ctx.limit_tokens} tokens in context${ctx.exact ? '' : ' (estimate)'}` }, `${compactNumber(ctx.used_tokens)}/${compactNumber(ctx.limit_tokens)}`)
      : undefined;
  return el(
    doc,
    'header',
    {},
    el(doc, 'div', { class: 'title', title: t?.title ?? '' }, t?.title || 'New conversation'),
    el(doc, 'div', { class: 'meta' }, t?.model ? el(doc, 'span', { class: 'model', title: 'Model' }, t.model) : undefined, select, meter),
  );
}

/** What the panel shows while the agent is not connected. */
export function connectionNode(doc: Document, s: ViewState): HTMLElement | undefined {
  if (s.connection === 'ready') return undefined;
  if (s.connection === 'starting') return el(doc, 'div', { class: 'banner' }, 'Starting the agent…');
  return el(
    doc,
    'div',
    { class: 'banner failed', role: 'alert' },
    el(doc, 'div', {}, s.problem ?? 'The agent is not running.'),
    el(
      doc,
      'div',
      { class: 'buttons' },
      el(doc, 'button', { 'data-action': 'restart', class: 'primary' }, 'Restart'),
      el(doc, 'button', { 'data-action': 'login' }, 'Sign in…'),
      el(doc, 'button', { 'data-action': 'showLog' }, 'Show log'),
    ),
  );
}

/**
 * Keeps a list's children in step with the entries: an entry whose content did not change
 * keeps its node (so open details and text selection survive streaming).
 */
export class EntryList {
  readonly #root: HTMLElement;
  readonly #doc: Document;
  #nodes = new Map<string, { sig: string; node: HTMLElement }>();

  constructor(doc: Document, root: HTMLElement) {
    this.#doc = doc;
    this.#root = root;
  }

  update(entries: Entry[]): void {
    const next = new Map<string, { sig: string; node: HTMLElement }>();
    const order: HTMLElement[] = [];
    for (const e of entries) {
      const sig = JSON.stringify(e);
      const old = this.#nodes.get(e.id);
      let node: HTMLElement;
      if (old && old.sig === sig) node = old.node;
      else {
        node = entryNode(this.#doc, e);
        // Keep a details element open or closed as the user left it.
        if (old && old.node.tagName === 'DETAILS' && node.tagName === 'DETAILS') {
          if ((old.node as HTMLDetailsElement).open) node.setAttribute('open', '');
          else if (e.kind !== 'reasoning' || !e.streaming) node.removeAttribute('open');
        }
      }
      next.set(e.id, { sig, node });
      order.push(node);
    }
    // Drop the nodes that were replaced or whose entry is gone, then put the rest in order.
    const keep = new Set<Node>(order);
    for (const child of [...this.#root.childNodes]) if (!keep.has(child)) child.remove();
    let cursor = this.#root.firstChild;
    for (const node of order) {
      if (cursor === node) {
        cursor = cursor.nextSibling;
        continue;
      }
      this.#root.insertBefore(node, cursor);
    }
    while (cursor) {
      const n = cursor.nextSibling;
      cursor.remove();
      cursor = n;
    }
    this.#nodes = next;
  }
}
