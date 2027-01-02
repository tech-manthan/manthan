// The chat panel: a webview view in the Manthan side bar.

import { randomBytes } from 'node:crypto';

import * as vscode from 'vscode';

import type { ViewState } from '../state.ts';
import { chatHtml } from '../webview/html.ts';
import { parseFromWebview, type FromWebview, type ToWebview } from '../webview/messages.ts';

/** Hosts the webview and forwards its messages. */
export class ChatView implements vscode.WebviewViewProvider, vscode.Disposable {
  static readonly viewId = 'manthan.chat';
  #view: vscode.WebviewView | undefined;
  #ready = false;
  #state: ViewState | undefined;
  #timer: ReturnType<typeof setTimeout> | undefined;
  readonly #extensionUri: vscode.Uri;
  readonly #onMessage: (m: FromWebview) => void;
  readonly #disposables: vscode.Disposable[] = [];

  constructor(extensionUri: vscode.Uri, onMessage: (m: FromWebview) => void) {
    this.#extensionUri = extensionUri;
    this.#onMessage = onMessage;
  }

  resolveWebviewView(view: vscode.WebviewView): void {
    this.#view = view;
    this.#ready = false;
    const media = vscode.Uri.joinPath(this.#extensionUri, 'media');
    const dist = vscode.Uri.joinPath(this.#extensionUri, 'dist');
    view.webview.options = { enableScripts: true, localResourceRoots: [media, dist] };
    view.webview.html = chatHtml({
      cspSource: view.webview.cspSource,
      nonce: randomBytes(16).toString('base64'),
      script: view.webview.asWebviewUri(vscode.Uri.joinPath(dist, 'webview.js')).toString(),
      style: view.webview.asWebviewUri(vscode.Uri.joinPath(media, 'chat.css')).toString(),
    });
    this.#disposables.push(
      view.webview.onDidReceiveMessage((raw: unknown) => {
        const m = parseFromWebview(raw);
        if (!m) return;
        if (m.type === 'ready') {
          this.#ready = true;
          this.#flush();
        }
        this.#onMessage(m);
      }),
      view.onDidDispose(() => {
        this.#view = undefined;
        this.#ready = false;
      }),
    );
  }

  /** Sends the state, at most about 30 times a second while text streams in. */
  update(state: ViewState): void {
    this.#state = state;
    if (this.#timer) return;
    this.#timer = setTimeout(() => {
      this.#timer = undefined;
      this.#flush();
    }, 33);
  }

  post(message: ToWebview): void {
    if (this.#view && this.#ready) void this.#view.webview.postMessage(message);
  }

  /** Shows the panel and puts the cursor in the composer. */
  async reveal(): Promise<void> {
    if (this.#view) this.#view.show(false);
    else await vscode.commands.executeCommand(`${ChatView.viewId}.focus`);
    this.post({ type: 'focus' });
  }

  #flush(): void {
    // The state is serialised by postMessage; a snapshot keeps later changes out of it.
    if (this.#state) this.post({ type: 'state', state: structuredClone(this.#state) });
  }

  dispose(): void {
    if (this.#timer) clearTimeout(this.#timer);
    for (const d of this.#disposables) d.dispose();
  }
}
