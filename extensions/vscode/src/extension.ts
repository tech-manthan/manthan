// The Manthan extension: starts `manthan app-server`, shows the chat, and connects approvals,
// diffs and editor context to it.

import { constants } from 'node:fs';
import { access, chmod } from 'node:fs/promises';
import { isAbsolute, join } from 'node:path';

import * as vscode from 'vscode';

import { bundledPath, resolveBinary } from './binary.ts';
import type { PermissionMode } from './protocol.ts';
import { AgentSession, describeError, spawnServer, tracing, type Launched } from './session.ts';
import { MODE_LABELS, statusView } from './status.ts';
import { ApprovalUi } from './ui/approvalUi.ts';
import { ChatView } from './ui/chatView.ts';
import { diagnosticsAttachment, fileAttachment, selectionAttachment, TerminalCapture } from './ui/editorContext.ts';
import type { AttachKind, FromWebview } from './webview/messages.ts';

/** The settings this extension reads (contributes.configuration in package.json). */
export interface Settings {
  binaryPath: string;
  extraArgs: string[];
  enableAppServer: boolean;
  model: string;
  mode: PermissionMode;
  openDiff: boolean;
  includeSelection: boolean;
  diagnosticsSeverity: string;
  maxDiagnostics: number;
  terminalLines: number;
  statusBar: boolean;
  trace: boolean;
}

function settings(): Settings {
  const c = vscode.workspace.getConfiguration('manthan');
  return {
    binaryPath: c.get<string>('binaryPath', ''),
    extraArgs: c.get<string[]>('extraArgs', []).filter((a) => typeof a === 'string'),
    enableAppServer: c.get<boolean>('enableAppServer', true),
    model: c.get<string>('model', ''),
    mode: c.get<PermissionMode>('mode', 'default'),
    openDiff: c.get<boolean>('approvals.openDiff', true),
    includeSelection: c.get<boolean>('context.includeSelection', false),
    diagnosticsSeverity: c.get<string>('context.diagnosticsSeverity', 'warning'),
    maxDiagnostics: c.get<number>('context.maxDiagnostics', 50),
    terminalLines: c.get<number>('terminal.maxOutputLines', 200),
    statusBar: c.get<boolean>('statusBar.enabled', true),
    trace: c.get<string>('trace', 'off') === 'messages',
  };
}

async function isExecutable(path: string): Promise<boolean> {
  try {
    await access(path, process.platform === 'win32' ? constants.F_OK : constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

function escapeGlob(text: string): string {
  return text.replace(/[*?[\]{}!]/g, (c) => `[${c}]`);
}

class Controller implements vscode.Disposable {
  readonly #context: vscode.ExtensionContext;
  readonly #log: vscode.LogOutputChannel;
  readonly #approvals: ApprovalUi;
  readonly #terminal = new TerminalCapture();
  readonly #status: vscode.StatusBarItem;
  readonly #view: ChatView;
  #session: AgentSession | undefined;
  #settings = settings();

  constructor(context: vscode.ExtensionContext) {
    this.#context = context;
    this.#log = vscode.window.createOutputChannel('Manthan', { log: true });
    this.#approvals = new ApprovalUi({
      readFile: async (path) => {
        try {
          return new TextDecoder().decode(await vscode.workspace.fs.readFile(vscode.Uri.file(path)));
        } catch {
          return undefined;
        }
      },
      openDiffOnRequest: () => this.#settings.openDiff,
      log: (l) => this.#log.info(l),
    });
    this.#status = vscode.window.createStatusBarItem('manthan.status', vscode.StatusBarAlignment.Right, 100);
    this.#status.name = 'Manthan';
    this.#status.command = 'manthan.setMode';
    this.#view = new ChatView(context.extensionUri, (m) => void this.#onMessage(m));
    context.subscriptions.push(
      this,
      this.#log,
      this.#approvals,
      this.#terminal,
      this.#status,
      this.#view,
      vscode.window.registerWebviewViewProvider(ChatView.viewId, this.#view, { webviewOptions: { retainContextWhenHidden: true } }),
      vscode.workspace.onDidChangeConfiguration((e) => this.#configChanged(e)),
      vscode.workspace.onDidChangeWorkspaceFolders(() => void this.restart()),
    );
    this.#register();
  }

  /** The chat state of the running session. */
  get state(): import('./state.ts').ViewState | undefined {
    return this.#session?.model.state;
  }

  /** Sends a message (the composer's path, without the webview). */
  async sendText(text: string): Promise<void> {
    await this.#onMessageOrThrow({ type: 'send', text });
  }

  /** The workspace folder the agent works in. */
  get cwd(): string | undefined {
    return vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  }

  #register(): void {
    const cmd = (id: string, fn: (...args: unknown[]) => unknown) =>
      this.#context.subscriptions.push(
        vscode.commands.registerCommand(id, async (...args: unknown[]) => {
          try {
            await fn(...args);
          } catch (e) {
            this.#error(e);
          }
        }),
      );
    cmd('manthan.openChat', () => this.#view.reveal());
    cmd('manthan.newThread', async () => {
      await (await this.#ensure()).newThread();
      await this.#view.reveal();
    });
    cmd('manthan.resumeThread', () => this.#resume());
    cmd('manthan.interrupt', () => this.#session?.interrupt());
    cmd('manthan.setMode', () => this.#pickMode());
    cmd('manthan.addSelection', () => this.#attach('selection'));
    cmd('manthan.addFile', (uri) => this.#attach('file', uri instanceof vscode.Uri ? uri : undefined));
    cmd('manthan.addDiagnostics', () => this.#attach('diagnostics'));
    cmd('manthan.addTerminalOutput', () => this.#attach('terminal'));
    cmd('manthan.reviewChanges', () => this.#reviewChanges());
    cmd('manthan.login', () => this.#login());
    cmd('manthan.restart', () => this.restart());
    cmd('manthan.showLog', () => this.#log.show());
    cmd('manthan.acceptChange', () => this.#approvals.answerActive('accept'));
    cmd('manthan.rejectChange', () => this.#approvals.answerActive('reject'));
    cmd('manthan.pickHunks', () => this.#approvals.answerActive('hunks'));
  }

  /** Starts the agent unless it runs. */
  async #ensure(): Promise<AgentSession> {
    if (this.#session && this.#session.model.state.connection === 'ready') return this.#session;
    if (this.#session && this.#session.model.state.connection === 'starting') {
      await this.#waitReady(this.#session);
      return this.#session;
    }
    await this.start();
    if (!this.#session) throw new Error('The agent did not start.');
    return this.#session;
  }

  async #waitReady(session: AgentSession): Promise<void> {
    for (let i = 0; i < 600 && session.model.state.connection === 'starting'; i += 1) await new Promise((r) => setTimeout(r, 50));
    if (session.model.state.connection !== 'ready') throw new Error(session.model.state.problem ?? 'The agent did not start.');
  }

  async start(): Promise<void> {
    const cwd = this.cwd;
    const s = this.#settings;
    const session = new AgentSession(
      {
        approve: (request, signal) => this.#approvals.approve(request, signal),
        answer: (request, signal) => this.#approvals.answer(request, signal),
        changed: () => this.#render(),
        log: (l) => this.#log.info(l),
        isFile: async (p) => {
          if (!cwd) return false;
          try {
            await vscode.workspace.fs.stat(vscode.Uri.file(isAbsolute(p) ? p : join(cwd, p)));
            return true;
          } catch {
            return false;
          }
        },
      },
      () => this.#launch(),
      {
        cwd: cwd ?? '',
        model: s.model,
        mode: s.mode,
        clientInfo: { name: 'manthan-vscode', version: String(this.#context.extension.packageJSON.version ?? '0.0.0') },
      },
    );
    this.#session = session;
    if (!cwd) {
      session.model.setConnection('failed', 'Open a folder to work with Manthan.');
      this.#render();
      return;
    }
    try {
      await session.start();
    } catch (e) {
      this.#log.error(`could not start the agent: ${describeError(e)}`);
    }
  }

  async #launch(): Promise<Launched> {
    const s = this.#settings;
    await this.#fixBundledMode();
    const binary = await resolveBinary({
      setting: s.binaryPath,
      extensionRoot: this.#context.extensionPath,
      platform: process.platform,
      isExecutable,
    });
    this.#log.info(`starting ${binary.command} app-server (${binary.source})`);
    const env: NodeJS.ProcessEnv = { ...process.env };
    if (s.enableAppServer) env.MANTHAN_CLI_APP_SERVER__ENABLED = 'true';
    const launched = spawnServer(binary.command, s.extraArgs, { cwd: this.cwd ?? process.cwd(), env });
    void launched.exited.then((x) => {
      if (x.stderr.trim()) this.#log.info(`app-server stderr:\n${x.stderr.trim()}`);
      this.#log.info(`app-server exited (${x.code ?? x.signal})`);
    });
    return s.trace ? { ...launched, transport: tracing(launched.transport, (l) => this.#log.trace(l)) } : launched;
  }

  /** An unpacker that lost the executable bit of the bundled binary: set it again. */
  async #fixBundledMode(): Promise<void> {
    if (process.platform === 'win32') return;
    const bundled = bundledPath(this.#context.extensionPath, process.platform);
    try {
      await access(bundled, constants.F_OK);
      if (!(await isExecutable(bundled))) await chmod(bundled, 0o755);
    } catch {
      // No bundled binary (the universal package): manthan comes from the setting or PATH.
    }
  }

  async restart(): Promise<void> {
    const old = this.#session;
    this.#session = undefined;
    if (old) await old.stop().catch((e: unknown) => this.#log.warn(`stopping: ${describeError(e)}`));
    await this.start();
  }

  #render(): void {
    const session = this.#session;
    if (!session) return;
    const state = session.model.state;
    this.#view.update(state);
    void vscode.commands.executeCommand('setContext', 'manthan.hasChanges', state.changes.length > 0 || state.checkpoints.length > 0);
    if (!this.#settings.statusBar) {
      this.#status.hide();
      return;
    }
    const v = statusView(state);
    this.#status.text = v.text;
    this.#status.tooltip = v.tooltip;
    this.#status.backgroundColor = v.warning ? new vscode.ThemeColor('statusBarItem.warningBackground') : undefined;
    this.#status.show();
  }

  async #onMessage(m: FromWebview): Promise<void> {
    try {
      await this.#onMessageOrThrow(m);
    } catch (e) {
      this.#error(e);
    }
  }

  async #onMessageOrThrow(m: FromWebview): Promise<void> {
    switch (m.type) {
      case 'ready':
        if (!this.#session) await this.start();
        this.#render();
        break;
      case 'send': {
        const session = await this.#ensure();
        if (this.#settings.includeSelection) {
          const a = selectionAttachment(vscode.window.activeTextEditor);
          if (a) session.model.addAttachment(a);
        }
        await session.send(m.text);
        break;
      }
      case 'interrupt':
        await this.#session?.interrupt();
        break;
      case 'newThread':
        await (await this.#ensure()).newThread();
        break;
      case 'resumeThread':
        await this.#resume();
        break;
      case 'setMode':
        await (await this.#ensure()).setMode(m.mode);
        break;
      case 'attach':
        await this.#attach(m.what);
        break;
      case 'removeAttachment':
        this.#session?.model.removeAttachment(m.id);
        this.#render();
        break;
      case 'mentionQuery':
        this.#view.post({ type: 'mentions', query: m.query, items: await this.#findFiles(m.query) });
        break;
      case 'approval':
        await this.#approvals.quick(m.approvalId, m.choice);
        break;
      case 'question':
        this.#approvals.reopenQuestion(m.id);
        break;
      case 'openChange':
        await this.#openChange(m.path);
        break;
      case 'openFile':
        await vscode.window.showTextDocument(vscode.Uri.file(m.path));
        break;
      case 'restart':
        await this.restart();
        break;
      case 'login':
        await this.#login();
        break;
      case 'showLog':
        this.#log.show();
        break;
      default:
        break;
    }
  }

  async #findFiles(query: string): Promise<string[]> {
    if (!this.cwd) return [];
    const pattern = query === '' ? '**/*' : `**/*${escapeGlob(query)}*`;
    const uris = await vscode.workspace.findFiles(pattern, '**/{node_modules,.git,target,dist}/**', 30);
    return uris
      .map((u) => vscode.workspace.asRelativePath(u, false))
      .sort((a, b) => a.length - b.length || a.localeCompare(b))
      .slice(0, 15);
  }

  async #attach(what: AttachKind, uri?: vscode.Uri): Promise<void> {
    const session = await this.#ensure();
    const editor = vscode.window.activeTextEditor;
    const s = this.#settings;
    let a;
    switch (what) {
      case 'selection':
        a = selectionAttachment(editor);
        if (!a) void vscode.window.showInformationMessage('Select some text in an editor first.');
        break;
      case 'file':
        a = uri ? { kind: 'file' as const, label: `@${vscode.workspace.asRelativePath(uri, false)}`, value: vscode.workspace.asRelativePath(uri, false) } : fileAttachment(editor);
        if (!a) void vscode.window.showInformationMessage('Open a file first.');
        break;
      case 'diagnostics':
        a = diagnosticsAttachment({ severity: s.diagnosticsSeverity, max: s.maxDiagnostics });
        if (!a) void vscode.window.showInformationMessage('The editor reports no problems at this severity.');
        break;
      case 'terminal':
        a = this.#terminal.attachment(s.terminalLines);
        if (!a) void vscode.window.showInformationMessage('No terminal command has finished yet. Terminal output needs shell integration (on by default for bash, zsh, fish and PowerShell).');
        break;
      default:
        break;
    }
    if (a) session.model.addAttachment(a);
    this.#render();
    await this.#view.reveal();
  }

  async #pickMode(): Promise<void> {
    const session = await this.#ensure();
    const current = session.model.state.thread?.mode;
    const descriptions: Record<string, string> = {
      plan: 'read only: plans, changes nothing',
      default: 'asks before edits and commands',
      'accept-edits': 'edits without asking, asks before commands',
      auto: 'rules and classifier decide',
      bypass: 'never asks',
    };
    const picked = await vscode.window.showQuickPick(
      Object.entries(MODE_LABELS).map(([mode, label]) => ({ label, description: `${descriptions[mode] ?? ''}${mode === current ? ' (current)' : ''}`, mode: mode as PermissionMode })),
      { title: 'Permission mode' },
    );
    if (picked) await session.setMode(picked.mode);
  }

  async #resume(): Promise<void> {
    const session = await this.#ensure();
    const threads = await session.listThreads();
    const mine = threads.filter((t) => !this.cwd || t.cwd === this.cwd || t.project_root === this.cwd);
    const picked = await vscode.window.showQuickPick(
      (mine.length > 0 ? mine : threads).map((t) => ({ label: t.title || '(untitled)', description: new Date(t.updated_at).toLocaleString(), detail: t.cwd, id: t.id })),
      { title: 'Resume a conversation', matchOnDetail: true },
    );
    if (picked) {
      await session.resume(picked.id);
      await this.#view.reveal();
    }
  }

  async #openChange(path: string): Promise<void> {
    const pending = this.#session?.model.state.approvals.find((a) => a.prompt.detail.type === 'file_change' && a.prompt.detail.path === path);
    if (pending) {
      await this.#approvals.quick(pending.approval_id, 'open');
      return;
    }
    if (await this.#approvals.reviewApplied(path)) return;
    const uri = vscode.Uri.file(path);
    try {
      await vscode.commands.executeCommand('git.openChange', uri);
    } catch {
      await vscode.window.showTextDocument(uri);
    }
  }

  async #reviewChanges(): Promise<void> {
    const session = await this.#ensure();
    const state = session.model.state;
    type Item = vscode.QuickPickItem & { path?: string; undo?: string };
    const items: Item[] = state.changes.map((c) => ({ label: vscode.workspace.asRelativePath(c.path), description: c.status, path: c.path }));
    const last = state.checkpoints[state.checkpoints.length - 1];
    if (last && !state.running) {
      items.push({ label: '', kind: vscode.QuickPickItemKind.Separator });
      items.push({ label: "$(discard) Undo the last turn's file changes", description: last.files?.length ? `${last.files.length} file(s)` : undefined, undo: last.id });
    }
    if (items.length === 0) {
      void vscode.window.showInformationMessage('No files changed in this conversation.');
      return;
    }
    const picked = await vscode.window.showQuickPick(items, { title: 'Changed files' });
    if (!picked) return;
    if (picked.path) await this.#openChange(picked.path);
    else if (picked.undo) {
      const ok = await vscode.window.showWarningMessage("Restore the files to how they were before the last turn? Changes made since then are lost.", { modal: true }, 'Restore');
      if (ok === 'Restore') await session.op({ type: 'rewind_before', checkpoint_id: picked.undo, scope: 'files' });
    }
  }

  async #login(): Promise<void> {
    const s = this.#settings;
    const binary = await resolveBinary({ setting: s.binaryPath, extensionRoot: this.#context.extensionPath, platform: process.platform, isExecutable });
    const terminal = vscode.window.createTerminal({ name: 'Manthan sign-in', shellPath: binary.command, shellArgs: ['login'], cwd: this.cwd });
    terminal.show();
    const done = vscode.window.onDidCloseTerminal(async (t) => {
      if (t !== terminal) return;
      done.dispose();
      if (t.exitStatus?.code === 0) {
        const again = await vscode.window.showInformationMessage('Signed in. Restart the agent to use the new sign-in?', 'Restart');
        if (again === 'Restart') await this.restart();
      }
    });
    this.#context.subscriptions.push(done);
  }

  #configChanged(e: vscode.ConfigurationChangeEvent): void {
    if (!e.affectsConfiguration('manthan')) return;
    const before = this.#settings;
    this.#settings = settings();
    this.#session?.updateOptions({ model: this.#settings.model, mode: this.#settings.mode });
    this.#render();
    const restartKeys = ['manthan.binaryPath', 'manthan.extraArgs', 'manthan.enableAppServer', 'manthan.trace'];
    if (restartKeys.some((k) => e.affectsConfiguration(k)) && before) {
      void vscode.window.showInformationMessage('Restart the agent to use the new settings?', 'Restart').then((r) => {
        if (r === 'Restart') void this.restart();
      });
    }
  }

  #error(e: unknown): void {
    const message = describeError(e);
    this.#log.error(message);
    void vscode.window.showErrorMessage(`Manthan: ${message}`, 'Show log').then((r) => {
      if (r) this.#log.show();
    });
  }

  /** Stops the agent process (shutdown, then kill if it does not exit in time). */
  async stopAgent(): Promise<void> {
    const session = this.#session;
    this.#session = undefined;
    await session?.stop().catch((e: unknown) => this.#log.warn(`stopping: ${describeError(e)}`));
  }

  dispose(): void {
    void this.stopAgent();
  }
}

/** What `activate` returns: enough for the integration tests to see and drive the chat. */
export interface ExtensionApi {
  /** The chat state now (undefined before the agent started). */
  state(): import('./state.ts').ViewState | undefined;
  /** Sends a message as the composer would. */
  send(text: string): Promise<void>;
}

let current: Controller | undefined;

/** Called by VS Code when the chat view opens or a command runs. */
export function activate(context: vscode.ExtensionContext): ExtensionApi {
  const c = new Controller(context);
  current = c;
  return { state: () => c.state, send: (text) => c.sendText(text) };
}

/** Called by VS Code when the window closes: sends `shutdown` so transcripts are flushed. */
export async function deactivate(): Promise<void> {
  const c = current;
  current = undefined;
  await c?.stopAgent();
}
