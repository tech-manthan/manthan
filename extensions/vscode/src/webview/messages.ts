// Messages between the extension and the chat webview. The extension checks every message
// from the webview with `parseFromWebview` before acting on it.

import type { PermissionMode } from '../protocol.ts';
import type { ViewState } from '../state.ts';

/** Extension → webview. */
export type ToWebview =
  | { type: 'state'; state: ViewState }
  | { type: 'mentions'; query: string; items: string[] }
  | { type: 'focus' }
  | { type: 'insert'; text: string };

/** What the attach buttons add. */
export type AttachKind = 'selection' | 'file' | 'diagnostics' | 'terminal';

/** Webview → extension. */
export type FromWebview =
  | { type: 'ready' }
  | { type: 'send'; text: string }
  | { type: 'interrupt' }
  | { type: 'newThread' }
  | { type: 'resumeThread' }
  | { type: 'setMode'; mode: PermissionMode }
  | { type: 'attach'; what: AttachKind }
  | { type: 'removeAttachment'; id: string }
  | { type: 'mentionQuery'; query: string }
  | { type: 'approval'; approvalId: string; choice: 'allow_once' | 'deny' | 'open' }
  | { type: 'question'; id: string }
  | { type: 'openChange'; path: string }
  | { type: 'openFile'; path: string }
  | { type: 'restart' }
  | { type: 'login' }
  | { type: 'showLog' };

const MODES: readonly string[] = ['plan', 'default', 'accept-edits', 'bypass', 'auto'];
const ATTACH: readonly string[] = ['selection', 'file', 'diagnostics', 'terminal'];
const CHOICES: readonly string[] = ['allow_once', 'deny', 'open'];
const BARE = new Set(['ready', 'interrupt', 'newThread', 'resumeThread', 'restart', 'login', 'showLog']);

/** The longest message text accepted from the composer (the server has its own limits too). */
export const MAX_TEXT = 1_000_000;

function str(v: unknown, max = 4096): v is string {
  return typeof v === 'string' && v.length <= max;
}

/** Checks a message from the webview; undefined when it is not one this version sends. */
export function parseFromWebview(raw: unknown): FromWebview | undefined {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) return undefined;
  const m = raw as Record<string, unknown>;
  const type = m.type;
  if (typeof type !== 'string') return undefined;
  if (BARE.has(type)) return { type } as FromWebview;
  switch (type) {
    case 'send':
      return str(m.text, MAX_TEXT) ? { type, text: m.text } : undefined;
    case 'setMode':
      return typeof m.mode === 'string' && MODES.includes(m.mode) ? { type, mode: m.mode as PermissionMode } : undefined;
    case 'attach':
      return typeof m.what === 'string' && ATTACH.includes(m.what) ? { type, what: m.what as AttachKind } : undefined;
    case 'removeAttachment':
    case 'question':
      return str(m.id, 200) ? ({ type, id: m.id } as FromWebview) : undefined;
    case 'mentionQuery':
      return str(m.query, 500) ? { type, query: m.query } : undefined;
    case 'approval':
      return str(m.approvalId, 200) && typeof m.choice === 'string' && CHOICES.includes(m.choice)
        ? { type, approvalId: m.approvalId, choice: m.choice as 'allow_once' | 'deny' | 'open' }
        : undefined;
    case 'openChange':
    case 'openFile':
      return str(m.path) && m.path !== '' ? ({ type, path: m.path } as FromWebview) : undefined;
    default:
      return undefined;
  }
}
