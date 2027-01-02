// Editor context for a message: `@file` mentions, selections, problems and terminal output,
// turned into the protocol's `UserInput`. Pure: the editor side passes plain data in.

import type { Attachment } from './state.ts';

/** An attachment before the chat model gives it an id. */
export type NewAttachment = Omit<Attachment, 'id'>;
import type { UserContent, UserInput } from './protocol.ts';

/** A span of the composer text: plain text, or an `@path` that may be a file. */
export type Piece = { type: 'text'; text: string } | { type: 'mention'; path: string; raw: string };

// `@` at the start, after whitespace or an opening bracket or quote, then a path without spaces. A trailing `.`, `,`, `:`,
// `;`, `)` or `?`/`!` ends a sentence rather than the path.
const MENTION = /(^|[\s([{"'])@([^\s@]+)/g;
const TRAILING = /[.,:;)?!]+$/;

/** Splits composer text into text and `@path` pieces (an e-mail address is not a mention). */
export function splitMentions(text: string): Piece[] {
  const out: Piece[] = [];
  let last = 0;
  for (const m of text.matchAll(MENTION)) {
    const lead = m[1] ?? '';
    let path = m[2] ?? '';
    const trail = TRAILING.exec(path)?.[0] ?? '';
    if (trail) path = path.slice(0, -trail.length);
    if (path === '') continue;
    const start = (m.index ?? 0) + lead.length;
    if (start > last) out.push({ type: 'text', text: text.slice(last, start) });
    out.push({ type: 'mention', path, raw: `@${path}` });
    last = start + 1 + path.length;
  }
  if (last < text.length) out.push({ type: 'text', text: text.slice(last) });
  return out;
}

/**
 * Builds the message. Mentions whose path `isFile` does not accept stay text (so `@someone`
 * in prose is not sent as a missing file). File attachments become mentions; the other
 * attachments become text blocks after the message.
 */
export async function buildInput(
  text: string,
  attachments: readonly Attachment[],
  isFile: (path: string) => Promise<boolean>,
): Promise<UserInput> {
  const content: UserContent[] = [];
  const pushText = (t: string) => {
    if (t === '') return;
    const prev = content[content.length - 1];
    if (prev && prev.type === 'text') prev.text += t;
    else content.push({ type: 'text', text: t });
  };
  const mentioned = new Set<string>();
  for (const piece of splitMentions(text.trim())) {
    if (piece.type === 'text') pushText(piece.text);
    else if (await isFile(piece.path)) {
      content.push({ type: 'mention', path: piece.path });
      mentioned.add(piece.path);
    } else pushText(piece.raw);
  }
  for (const a of attachments) {
    if (a.kind === 'file') {
      if (mentioned.has(a.value)) continue;
      mentioned.add(a.value);
      content.push({ type: 'mention', path: a.value });
    }
  }
  const blocks = attachments.filter((a) => a.kind !== 'file').map((a) => a.value);
  if (blocks.length > 0) pushText(`${content.length > 0 ? '\n\n' : ''}${blocks.join('\n\n')}`);
  // Trim the ends of the message, not the inside.
  const first = content[0];
  if (first && first.type === 'text') first.text = first.text.replace(/^\s+/, '');
  const last = content[content.length - 1];
  if (last && last.type === 'text') last.text = last.text.replace(/\s+$/, '');
  return { content: content.filter((c) => c.type !== 'text' || c.text !== '') };
}

/** A fence that does not occur in `text`. */
export function fenceFor(text: string): string {
  let fence = '```';
  while (text.includes(fence)) fence += '`';
  return fence;
}

/** A selection as a text block. Lines are 1-based and inclusive. */
export function selectionBlock(path: string, startLine: number, endLine: number, languageId: string, text: string): NewAttachment {
  const fence = fenceFor(text);
  const range = startLine === endLine ? `line ${startLine}` : `lines ${startLine}-${endLine}`;
  const body = text.endsWith('\n') ? text : `${text}\n`;
  return {
    kind: 'selection',
    label: `${path}:${startLine === endLine ? startLine : `${startLine}-${endLine}`}`,
    value: `Selected in ${path} (${range}):\n${fence}${languageId}\n${body}${fence}`,
  };
}

/** One problem, as VS Code reports it (severity: 0 error, 1 warning, 2 information, 3 hint). */
export interface Problem {
  path: string;
  /** 1-based. */
  line: number;
  /** 1-based. */
  column: number;
  severity: 0 | 1 | 2 | 3;
  message: string;
  source?: string;
  code?: string;
}

const SEVERITY_NAMES = ['error', 'warning', 'information', 'hint'] as const;

/** The severity setting as VS Code's number (problems at it or more severe are kept). */
export function severityLimit(name: string): 0 | 1 | 2 | 3 {
  const i = SEVERITY_NAMES.indexOf(name as (typeof SEVERITY_NAMES)[number]);
  return (i < 0 ? 1 : i) as 0 | 1 | 2 | 3;
}

/** Problems as a text block: most severe first, then by path and line, at most `max`. */
export function problemsBlock(problems: readonly Problem[], limit: 0 | 1 | 2 | 3, max: number): NewAttachment | undefined {
  const kept = problems
    .filter((p) => p.severity <= limit)
    .sort((a, b) => a.severity - b.severity || a.path.localeCompare(b.path) || a.line - b.line || a.column - b.column);
  if (kept.length === 0) return undefined;
  const shown = kept.slice(0, Math.max(1, max));
  const lines = shown.map((p) => {
    const tag = [p.source, p.code].filter(Boolean).join(' ');
    return `- ${p.path}:${p.line}:${p.column} ${SEVERITY_NAMES[p.severity]}${tag ? ` [${tag}]` : ''}: ${p.message.replace(/\s*\n\s*/g, ' ')}`;
  });
  const more = kept.length > shown.length ? `\n(${kept.length - shown.length} more not shown)` : '';
  const files = new Set(shown.map((p) => p.path));
  const counts = SEVERITY_NAMES.map((name, i) => [name, kept.filter((p) => p.severity === i).length] as const)
    .filter(([, n]) => n > 0)
    .map(([name, n]) => `${n} ${name}${n === 1 ? '' : 's'}`)
    .join(', ');
  return {
    kind: 'diagnostics',
    label: `Problems (${counts})`,
    value: `Problems reported by the editor in ${files.size} file${files.size === 1 ? '' : 's'}:\n${lines.join('\n')}${more}`,
  };
}

// Colours, cursor movement and other terminal control sequences.
// eslint-disable-next-line no-control-regex
const ANSI = /\u001b\[[0-9;?]*[ -/]*[@-~]|\u001b\][^\u0007\u001b]*(?:\u0007|\u001b\\)|\u001b[@-Z\\-_]/g;

/** Terminal output without control sequences, `\r\n` as `\n`, overwritten lines resolved. */
export function cleanTerminal(text: string): string {
  return text
    .replace(ANSI, '')
    .replace(/\r\n/g, '\n')
    .split('\n')
    .map((line) => {
      // A bare `\r` returns to the start of the line: keep what was written last.
      const parts = line.split('\r');
      return parts[parts.length - 1] ?? '';
    })
    .join('\n');
}

/** The last `maxLines` lines of a command's output as a text block. */
export function terminalBlock(command: string | undefined, output: string, exitCode: number | undefined, maxLines: number): NewAttachment {
  const lines = cleanTerminal(output).replace(/\n+$/, '').split('\n');
  const kept = lines.slice(-Math.max(1, maxLines));
  const cut = lines.length - kept.length;
  const body = `${cut > 0 ? `(${cut} earlier lines left out)\n` : ''}${kept.join('\n')}`;
  const fence = fenceFor(body);
  const head = command ? `Terminal output of \`${command.replace(/`/g, "'")}\`` : 'Terminal output';
  const exit = exitCode === undefined ? '' : ` (exit code ${exitCode})`;
  return {
    kind: 'terminal',
    label: command ? `$ ${command.length > 40 ? `${command.slice(0, 39)}…` : command}` : 'Terminal output',
    value: `${head}${exit}:\n${fence}\n${body}\n${fence}`,
  };
}
