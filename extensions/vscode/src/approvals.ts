// What an approval prompt offers, and how each choice becomes an `ApprovalDecision`. Pure; the
// quick picks and the diff editor that show these live in ui/approvalUi.ts.

import { applyDiff, parseUnifiedDiff, type FileDiff } from './diff.ts';
import type { ApprovalDecision, ApprovalRequest } from './protocol.ts';

/** One choice of the approval quick pick. */
export interface Choice {
  id: 'allow_once' | 'allow_session' | 'allow_always' | 'edit_command' | 'review_diff' | 'pick_hunks' | 'deny' | 'deny_note';
  label: string;
  description?: string;
  detail?: string;
}

/** The tools whose file-change approvals can be answered hunk by hunk (their inputs are known). */
const HUNK_TOOLS = new Set(['write', 'edit']);

/** The choices for a request, in the order the quick pick shows them. */
export function choicesFor(request: ApprovalRequest, options: { hunks: number } = { hunks: 0 }): Choice[] {
  const p = request.prompt;
  const rule = p.suggested_rules?.[0];
  const out: Choice[] = [];
  if (p.detail.type === 'file_change') out.push({ id: 'review_diff', label: '$(diff) Show the diff', description: 'open it in the diff editor' });
  out.push({ id: 'allow_once', label: '$(check) Allow once', description: p.detail.type === 'file_change' ? 'accept this file' : undefined });
  if (p.detail.type === 'file_change' && options.hunks > 1 && HUNK_TOOLS.has(p.tool)) {
    out.push({ id: 'pick_hunks', label: '$(list-selection) Accept some hunks...', description: `${options.hunks} hunks` });
  }
  if (p.detail.type === 'command' && p.tool === 'bash') {
    out.push({ id: 'edit_command', label: '$(edit) Edit the command, then run it' });
  }
  if (rule) {
    out.push({ id: 'allow_session', label: '$(pass) Allow for this session', description: rule });
    out.push({ id: 'allow_always', label: '$(pass-filled) Always allow in this project', description: rule, detail: 'writes the rule to the project settings' });
  }
  out.push({ id: 'deny', label: '$(close) Deny', description: p.detail.type === 'file_change' ? 'reject this file' : undefined });
  out.push({ id: 'deny_note', label: '$(comment) Deny and tell the agent why...' });
  return out;
}

/** The title line of the quick pick. */
export function titleFor(request: ApprovalRequest): string {
  return `Manthan wants to: ${request.prompt.summary}`;
}

/** The placeholder line: what exactly happens, and why it asks. */
export function placeholderFor(request: ApprovalRequest): string {
  const d = request.prompt.detail;
  const what =
    d.type === 'command' ? `$ ${d.command}` : d.type === 'fetch' ? d.url : d.type === 'file_change' ? d.path : request.prompt.tool;
  return `${what}  (${request.prompt.reason})`;
}

/** The decision for a simple choice (those that need no more input). */
export function simpleDecision(request: ApprovalRequest, choice: Choice['id']): ApprovalDecision | undefined {
  const rule = request.prompt.suggested_rules?.[0];
  switch (choice) {
    case 'allow_once':
      return { type: 'allow_once' };
    case 'allow_session':
      return rule ? { type: 'allow_session', rule } : undefined;
    case 'allow_always':
      return rule ? { type: 'allow_always', rule } : undefined;
    case 'deny':
      return { type: 'deny' };
    default:
      return undefined;
  }
}

/** Deny with a note for the model (an empty note is a plain deny). */
export function denyWithNote(note: string | undefined): ApprovalDecision {
  const n = note?.trim();
  return n ? { type: 'deny', note: n } : { type: 'deny' };
}

/** Run an edited command instead (bash's input is `{command, ...}`; other fields are kept). */
export function editedCommand(original: unknown, command: string): ApprovalDecision {
  const base = typeof original === 'object' && original !== null && !Array.isArray(original) ? { ...(original as Record<string, unknown>) } : {};
  base.command = command;
  return { type: 'edit_then_allow', input: base };
}

/** A file-change approval, read against the file as it is on disk now. */
export interface ProposedChange {
  path: string;
  tool: string;
  diff: FileDiff;
  /** The file now (empty for a new file). */
  before: string;
  /** The file with every hunk applied. */
  after: string;
}

/** Reads a file-change approval. Throws a `DiffError` when the diff does not fit `before`. */
export function proposedChange(request: ApprovalRequest, before: string): ProposedChange | undefined {
  const d = request.prompt.detail;
  if (d.type !== 'file_change') return undefined;
  const diff = parseUnifiedDiff(d.diff);
  return { path: d.path, tool: request.prompt.tool, diff, before, after: applyDiff(before, diff) };
}

/**
 * The decision for accepting only the hunks in `accepted`: all of them is `allow_once`, none
 * is `deny`; otherwise the tool runs with an input that writes the partly changed file. The
 * `write` tool gets the new content; the `edit` tool replaces the whole current text with it.
 * Undefined when the tool's input cannot express it (then only accept or reject the file).
 */
export function hunkDecision(change: ProposedChange, accepted: ReadonlySet<number>): ApprovalDecision | undefined {
  const total = change.diff.hunks.length;
  const chosen = [...accepted].filter((i) => i >= 0 && i < total);
  if (chosen.length === total) return { type: 'allow_once' };
  if (chosen.length === 0) return { type: 'deny', note: 'The user rejected every hunk of this change.' };
  // `edit` needs text to replace, so a new file can only be taken whole.
  if (change.tool !== 'write' && !(change.tool === 'edit' && change.before !== '')) return undefined;
  const content = applyDiff(change.before, change.diff, new Set(chosen));
  if (change.tool === 'write') return { type: 'edit_then_allow', input: { path: change.path, content } };
  return { type: 'edit_then_allow', input: { path: change.path, old_string: change.before, new_string: content } };
}
