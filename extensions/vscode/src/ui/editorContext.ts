// Context from the editor: the selection, the current file, the problems and the output of the
// last terminal command (through VS Code's shell integration).

import * as vscode from 'vscode';

import { problemsBlock, selectionBlock, severityLimit, terminalBlock, type NewAttachment, type Problem } from '../context.ts';

/** The path the agent should see: relative to the workspace folder when inside it. */
export function shownPath(uri: vscode.Uri): string {
  return vscode.workspace.asRelativePath(uri, false);
}

/** The selection of the active editor; undefined when nothing is selected. */
export function selectionAttachment(editor: vscode.TextEditor | undefined): NewAttachment | undefined {
  if (!editor || editor.selection.isEmpty) return undefined;
  const sel = editor.selection;
  // A selection that ends at column 0 of a line does not include that line.
  const endLine = sel.end.character === 0 && sel.end.line > sel.start.line ? sel.end.line - 1 : sel.end.line;
  const text = editor.document.getText(sel);
  return selectionBlock(shownPath(editor.document.uri), sel.start.line + 1, endLine + 1, editor.document.languageId, text);
}

/** The active editor's file as a mention. */
export function fileAttachment(editor: vscode.TextEditor | undefined): NewAttachment | undefined {
  const uri = editor?.document.uri;
  if (!uri || uri.scheme !== 'file') return undefined;
  const path = shownPath(uri);
  return { kind: 'file', label: `@${path}`, value: path };
}

/** The problems of the workspace (or of one file). */
export function diagnosticsAttachment(options: { severity: string; max: number; uri?: vscode.Uri }): NewAttachment | undefined {
  const all: [vscode.Uri, readonly vscode.Diagnostic[]][] = options.uri ? [[options.uri, vscode.languages.getDiagnostics(options.uri)]] : vscode.languages.getDiagnostics();
  const problems: Problem[] = [];
  for (const [uri, list] of all) {
    if (uri.scheme !== 'file') continue;
    for (const d of list) {
      const code = typeof d.code === 'object' && d.code !== null ? String(d.code.value) : d.code === undefined ? undefined : String(d.code);
      problems.push({
        path: shownPath(uri),
        line: d.range.start.line + 1,
        column: d.range.start.character + 1,
        severity: d.severity as 0 | 1 | 2 | 3,
        message: d.message,
        source: d.source,
        code,
      });
    }
  }
  return problemsBlock(problems, severityLimit(options.severity), options.max);
}

/** The last command that ended in a terminal, with its output. */
export interface TerminalRun {
  terminal: string;
  command: string;
  output: string;
  exitCode: number | undefined;
}

/** The most output kept per command while it runs (the attachment keeps the last lines). */
const MAX_CAPTURE = 512 * 1024;

/** Keeps the output of terminal commands, read through shell integration. */
export class TerminalCapture implements vscode.Disposable {
  #last: TerminalRun | undefined;
  readonly #running = new Map<vscode.TerminalShellExecution, { output: string }>();
  readonly #disposables: vscode.Disposable[] = [];

  constructor() {
    this.#disposables.push(
      vscode.window.onDidStartTerminalShellExecution((e) => {
        const entry = { output: '' };
        this.#running.set(e.execution, entry);
        void (async () => {
          try {
            for await (const chunk of e.execution.read()) {
              entry.output = (entry.output + chunk).slice(-MAX_CAPTURE);
            }
          } catch {
            // The terminal closed while reading.
          }
        })();
      }),
      vscode.window.onDidEndTerminalShellExecution((e) => {
        const entry = this.#running.get(e.execution);
        this.#running.delete(e.execution);
        // Give the reader a moment to take the last chunk.
        setTimeout(() => {
          this.#last = {
            terminal: e.terminal.name,
            command: e.execution.commandLine.value,
            output: entry?.output ?? '',
            exitCode: e.exitCode,
          };
        }, 50);
      }),
    );
  }

  /** The last finished command, if shell integration reported one. */
  get last(): TerminalRun | undefined {
    return this.#last;
  }

  attachment(maxLines: number): NewAttachment | undefined {
    const run = this.#last;
    if (!run) return undefined;
    return terminalBlock(run.command || undefined, run.output, run.exitCode, maxLines);
  }

  dispose(): void {
    for (const d of this.#disposables) d.dispose();
  }
}
