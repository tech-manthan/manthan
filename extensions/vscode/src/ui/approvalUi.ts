// Approvals and questions as VS Code quick picks, input boxes and diff editors.

import * as vscode from 'vscode';

import {
  choicesFor,
  denyWithNote,
  editedCommand,
  hunkDecision,
  placeholderFor,
  proposedChange,
  simpleDecision,
  titleFor,
  type Choice,
  type ProposedChange,
} from '../approvals.ts';
import { describeHunk } from '../diff.ts';
import type { ApprovalDecision, ApprovalRequest, InputRequest, InputResponse } from '../protocol.ts';
import { answerFromText, choicesForQuestion, elicitationFields, fieldValue } from '../questions.ts';

/** The URI scheme of proposed file contents shown in the diff editor. */
export const PROPOSED_SCHEME = 'manthan-proposed';

interface Pending {
  request: ApprovalRequest;
  resolve: (d: ApprovalDecision) => void;
  change?: ProposedChange;
  /** Why the diff could not be shown (the file changed, or the diff is not a whole file). */
  changeProblem?: string;
  pick?: vscode.QuickPick<vscode.QuickPickItem & { id: Choice['id'] }>;
}

interface PendingQuestion {
  request: InputRequest;
  ask: () => void;
}

/** What the approval UI needs from the rest of the extension. */
export interface ApprovalDeps {
  readFile(path: string): Promise<string | undefined>;
  openDiffOnRequest(): boolean;
  log(line: string): void;
}

/** Shows approvals and questions, and keeps the proposed contents the diff editor reads. */
export class ApprovalUi implements vscode.TextDocumentContentProvider, vscode.Disposable {
  readonly #pending = new Map<string, Pending>();
  readonly #questions = new Map<string, PendingQuestion>();
  /** File contents before an accepted change, by path, for reviewing it later. */
  readonly before = new Map<string, string>();
  readonly #changed = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this.#changed.event;
  readonly #deps: ApprovalDeps;
  readonly #disposables: vscode.Disposable[] = [];

  constructor(deps: ApprovalDeps) {
    this.#deps = deps;
    this.#disposables.push(
      vscode.workspace.registerTextDocumentContentProvider(PROPOSED_SCHEME, this),
      vscode.window.tabGroups.onDidChangeTabs(() => this.#updateContext()),
      vscode.window.onDidChangeActiveTextEditor(() => this.#updateContext()),
    );
  }

  dispose(): void {
    for (const p of this.#pending.values()) p.pick?.dispose();
    for (const d of this.#disposables) d.dispose();
    this.#changed.dispose();
  }

  provideTextDocumentContent(uri: vscode.Uri): string {
    const q = new URLSearchParams(uri.query);
    const id = q.get('approval') ?? '';
    const p = this.#pending.get(id);
    if (q.get('side') === 'before') return p?.change?.before ?? this.before.get(uri.fsPath) ?? '';
    if (q.get('side') === 'snapshot') return this.before.get(uri.fsPath) ?? '';
    return p?.change?.after ?? '';
  }

  /** Asks the user; resolves with the decision. */
  async approve(request: ApprovalRequest, signal: AbortSignal): Promise<ApprovalDecision> {
    const decision = new Promise<ApprovalDecision>((resolve) => {
      const pending: Pending = { request, resolve };
      this.#pending.set(request.approval_id, pending);
      signal.addEventListener(
        'abort',
        () => {
          this.#finish(request.approval_id);
          resolve({ type: 'deny' });
        },
        { once: true },
      );
    });
    const pending = this.#pending.get(request.approval_id);
    if (pending && request.prompt.detail.type === 'file_change') {
      await this.#loadChange(pending);
      if (this.#deps.openDiffOnRequest() && pending.change) await this.openReview(request.approval_id);
    }
    this.showPick(request.approval_id);
    return decision;
  }

  /** The approval ids waiting for an answer. */
  get waiting(): string[] {
    return [...this.#pending.keys()];
  }

  /** Answers from the chat panel's buttons. */
  async quick(approvalId: string, choice: 'allow_once' | 'deny' | 'open'): Promise<void> {
    const p = this.#pending.get(approvalId);
    if (!p) return;
    if (choice === 'open') {
      if (p.change) await this.openReview(approvalId);
      this.showPick(approvalId);
      return;
    }
    this.#resolve(approvalId, choice === 'deny' ? { type: 'deny' } : { type: 'allow_once' });
  }

  /** Shows (or shows again) the quick pick of an approval. */
  showPick(approvalId: string): void {
    const p = this.#pending.get(approvalId);
    if (!p) return;
    p.pick?.dispose();
    const pick = vscode.window.createQuickPick<vscode.QuickPickItem & { id: Choice['id'] }>();
    p.pick = pick;
    pick.title = titleFor(p.request);
    pick.placeholder = p.changeProblem ? `${placeholderFor(p.request)} — ${p.changeProblem}` : placeholderFor(p.request);
    pick.ignoreFocusOut = true;
    pick.items = choicesFor(p.request, { hunks: p.change?.diff.hunks.length ?? 0 })
      .filter((c) => c.id !== 'review_diff' || p.change !== undefined)
      .map((c) => ({ id: c.id, label: c.label, description: c.description, detail: c.detail }));
    pick.onDidAccept(() => {
      const item = pick.selectedItems[0];
      pick.hide();
      if (item) void this.#choose(approvalId, item.id);
    });
    pick.onDidHide(() => {
      if (p.pick === pick) p.pick = undefined;
      pick.dispose();
    });
    pick.show();
  }

  async #choose(approvalId: string, choice: Choice['id']): Promise<void> {
    const p = this.#pending.get(approvalId);
    if (!p) return;
    const simple = simpleDecision(p.request, choice);
    if (simple) {
      this.#resolve(approvalId, simple);
      return;
    }
    switch (choice) {
      case 'review_diff':
        await this.openReview(approvalId);
        this.showPick(approvalId);
        return;
      case 'pick_hunks':
        await this.pickHunks(approvalId);
        return;
      case 'edit_command': {
        const d = p.request.prompt.detail;
        const value = await vscode.window.showInputBox({
          title: 'Edit the command',
          value: d.type === 'command' ? d.command : '',
          ignoreFocusOut: true,
          prompt: 'The agent runs this instead.',
        });
        if (value === undefined || value.trim() === '') this.showPick(approvalId);
        else this.#resolve(approvalId, editedCommand({}, value));
        return;
      }
      case 'deny_note': {
        const note = await vscode.window.showInputBox({ title: 'Deny', prompt: 'Tell the agent why, or what to do instead.', ignoreFocusOut: true });
        if (note === undefined) this.showPick(approvalId);
        else this.#resolve(approvalId, denyWithNote(note));
        return;
      }
      default:
        this.showPick(approvalId);
    }
  }

  /** Lets the user choose hunks of a file change. */
  async pickHunks(approvalId: string): Promise<void> {
    const p = this.#pending.get(approvalId);
    if (!p?.change) return;
    const change = p.change;
    const items = change.diff.hunks.map((h, i) => ({ label: `Hunk ${i + 1}`, description: describeHunk(h), picked: true, index: i }));
    const chosen = await vscode.window.showQuickPick(items, {
      canPickMany: true,
      title: `Accept which hunks of ${vscode.workspace.asRelativePath(change.path)}?`,
      placeHolder: 'Unticked hunks are rejected',
      ignoreFocusOut: true,
    });
    if (chosen === undefined) {
      this.showPick(approvalId);
      return;
    }
    const decision = hunkDecision(change, new Set(chosen.map((c) => c.index)));
    if (!decision) {
      void vscode.window.showWarningMessage('This change can only be accepted or rejected as a whole.');
      this.showPick(approvalId);
      return;
    }
    this.#resolve(approvalId, decision);
  }

  /** Opens the diff editor for a pending file change. */
  async openReview(approvalId: string): Promise<void> {
    const p = this.#pending.get(approvalId);
    if (!p?.change) return;
    const file = vscode.Uri.file(p.change.path);
    const query = `approval=${encodeURIComponent(approvalId)}`;
    const left = p.change.before === '' ? file.with({ scheme: PROPOSED_SCHEME, query: `${query}&side=before` }) : file;
    const right = file.with({ scheme: PROPOSED_SCHEME, query });
    this.#changed.fire(right);
    await vscode.commands.executeCommand('vscode.diff', left, right, `${vscode.workspace.asRelativePath(file)} (proposed by Manthan)`, { preview: true });
    this.#updateContext();
  }

  /** The approval of the diff editor in front, if it shows a pending change. */
  activeApproval(): string | undefined {
    const input = vscode.window.tabGroups.activeTabGroup.activeTab?.input;
    const uri = input instanceof vscode.TabInputTextDiff ? input.modified : vscode.window.activeTextEditor?.document.uri;
    if (!uri || uri.scheme !== PROPOSED_SCHEME) return undefined;
    const id = new URLSearchParams(uri.query).get('approval') ?? '';
    return this.#pending.has(id) ? id : undefined;
  }

  /** Editor title buttons of the diff editor. */
  answerActive(what: 'accept' | 'reject' | 'hunks'): void {
    const id = this.activeApproval();
    if (!id) return;
    if (what === 'hunks') void this.pickHunks(id);
    else this.#resolve(id, what === 'accept' ? { type: 'allow_once' } : { type: 'deny' });
  }

  /** Opens a diff of a file against the content it had before an accepted change. */
  async reviewApplied(path: string): Promise<boolean> {
    if (!this.before.has(path)) return false;
    const file = vscode.Uri.file(path);
    await vscode.commands.executeCommand('vscode.diff', file.with({ scheme: PROPOSED_SCHEME, query: 'side=snapshot' }), file, `${vscode.workspace.asRelativePath(file)} (before and now)`);
    return true;
  }

  /** Asks a question of the agent (`ask_user`) or of an MCP server. */
  async answer(request: InputRequest, signal: AbortSignal): Promise<InputResponse> {
    return new Promise<InputResponse>((resolve) => {
      let done = false;
      const finish = (r: InputResponse) => {
        if (done) return;
        done = true;
        this.#questions.delete(request.id);
        resolve(r);
      };
      signal.addEventListener('abort', () => finish({ type: 'cancel' }), { once: true });
      const ask = () => {
        void this.#ask(request).then((r) => {
          if (r) finish(r);
        });
      };
      this.#questions.set(request.id, { request, ask });
      ask();
    });
  }

  /** Shows a waiting question again (from the chat panel). */
  reopenQuestion(id: string): void {
    this.#questions.get(id)?.ask();
  }

  /** Undefined: dismissed, still waiting (the panel can reopen it). */
  async #ask(request: InputRequest): Promise<InputResponse | undefined> {
    const from = request.source.type === 'mcp_elicitation' ? `${request.source.server} asks` : 'Manthan asks';
    const fields = elicitationFields(request.schema);
    if (fields) {
      const values: Record<string, unknown> = {};
      for (const f of fields) {
        const raw = f.choices
          ? (await vscode.window.showQuickPick(f.choices, { title: `${from}: ${request.message}`, placeHolder: f.title, ignoreFocusOut: true }))
          : await vscode.window.showInputBox({ title: `${from}: ${request.message}`, prompt: f.title, ignoreFocusOut: true, validateInput: (v) => fieldValue(f, v).error });
        if (raw === undefined) return undefined;
        const v = fieldValue(f, raw);
        if (v.value !== undefined) values[f.name] = v.value;
      }
      return { type: 'accept', content: values };
    }
    const choices = choicesForQuestion(request);
    if (choices.length > 0) {
      const picked = await vscode.window.showQuickPick(choices, { title: from, placeHolder: request.message, ignoreFocusOut: true });
      if (!picked) return undefined;
      if (picked.answer === 'decline') return { type: 'decline' };
      if (picked.answer === 'option') return answerFromText(picked.value);
    }
    const text = await vscode.window.showInputBox({ title: from, prompt: request.message, ignoreFocusOut: true });
    return text === undefined ? undefined : answerFromText(text);
  }

  async #loadChange(p: Pending): Promise<void> {
    const d = p.request.prompt.detail;
    if (d.type !== 'file_change') return;
    // A notebook cell diff is not a diff of the whole file: show it as text only.
    if (p.request.prompt.tool === 'notebook_edit') {
      p.changeProblem = 'a notebook cell change: see the diff in the chat';
      return;
    }
    const before = (await this.#deps.readFile(d.path)) ?? '';
    try {
      p.change = proposedChange(p.request, before);
    } catch (e) {
      p.changeProblem = 'the diff does not match the file on disk';
      this.#deps.log(`cannot show the diff of ${d.path}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  #resolve(approvalId: string, decision: ApprovalDecision): void {
    const p = this.#pending.get(approvalId);
    if (!p) return;
    if (p.change && decision.type !== 'deny') this.before.set(p.change.path, p.change.before);
    this.#finish(approvalId);
    p.resolve(decision);
  }

  #finish(approvalId: string): void {
    const p = this.#pending.get(approvalId);
    if (!p) return;
    this.#pending.delete(approvalId);
    p.pick?.dispose();
    // Close the diff editor of this change.
    for (const group of vscode.window.tabGroups.all) {
      for (const tab of group.tabs) {
        const input = tab.input;
        if (input instanceof vscode.TabInputTextDiff && input.modified.scheme === PROPOSED_SCHEME && new URLSearchParams(input.modified.query).get('approval') === approvalId) {
          void vscode.window.tabGroups.close(tab);
        }
      }
    }
    this.#updateContext();
  }

  #updateContext(): void {
    const id = this.activeApproval();
    const hunks = id ? (this.#pending.get(id)?.change?.diff.hunks.length ?? 0) : 0;
    const tool = id ? this.#pending.get(id)?.request.prompt.tool : undefined;
    void vscode.commands.executeCommand('setContext', 'manthan.reviewingChange', id !== undefined);
    void vscode.commands.executeCommand('setContext', 'manthan.reviewHasHunks', hunks > 1 && (tool === 'write' || tool === 'edit'));
  }
}
