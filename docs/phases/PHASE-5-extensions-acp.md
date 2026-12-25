# Phase 5 — Editor Extensions + ACP

**Goal:** Manthan Agent works inside existing editors: a VS Code extension (also works in VSCodium, Cursor, Windsurf), and an Agent Client Protocol (ACP) adapter that gives Zed, JetBrains IDEs, Neovim and Emacs support without separate plugins.

**Entry criteria:** Phase 4 done (app-server protocol stable).
**Read first:** ARCHITECTURE-PLAN §2.3, §7.3; `docs/specs/app-server.md`. Check the current ACP spec at https://agentclientprotocol.com / https://zed.dev/acp before starting (it evolves).
**Detail level:** coordinator expands to checklists at phase start.

---

![PHASE-5-extensions-acp diagram 1](img/PHASE-5-extensions-acp-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    K["5.0 Contract step<br/>protocol version pin · ACP ↔ app-server mapping table"] --> A & B & C
    A["5.A VS Code extension"]
    B["5.B ACP adapter"]
    C["5.C JetBrains plugin (only if ACP is not enough)"]
    A & B & C --> D["5.D Cross-editor test matrix"]
    D --> V["5.V Verification"]
```

</details>

### 5.A VS Code extension — owns `extensions/vscode/`
- TypeScript, thin: bundles or downloads the `manthan` binary per platform, starts it in app-server mode over stdio, renders the chat in a webview.
- Features: chat panel, streaming, approvals as native VS Code dialogs/quick picks, diffs in VS Code's diff editor with accept/reject per file and per hunk, `@file` and selection context, diagnostics as context, terminal output capture, status bar (model, mode, tokens), login via device flow, settings page.
- Published to **both Open VSX and the VS Code Marketplace** (user decision 2026-12-25). Ask the user before each publish.
- The `manthan` binary is **bundled** in per-platform .vsix packages (user decision 2026-12-25), with no download on first run.
- **Voice input** in the chat panel (user decision 2026-12-25): transcribe on the Manthan Server (whisper.cpp, Phase 3.G) or in the editor locally, the same choice as the chat app.
- Designs: canvas section 17a.
- Tests: `@vscode/test-electron` integration tests.

### 5.B ACP adapter — owns `crates/manthan-acp`
- `manthan acp` mode speaking ACP over stdio, mapping to the app-server/agent-protocol (sessions, prompts, tool calls, permission requests, diffs, plans).
- Register in the ACP registry (ask the user before publishing).
- Tests: drive with an ACP test client; manual runs in Zed and a JetBrains IDE.

### 5.C JetBrains plugin (conditional)
- Only if ACP support in JetBrains lacks something important; otherwise skip and document.

### 5.D Cross-editor matrix
- Same 10 scripted scenarios (ask, edit with approval, run tests, deny, resume, MCP tool, image input) run in VS Code, Zed, one JetBrains IDE, Neovim.

## Exit criteria
1. VS Code extension installs from a `.vsix` on macOS/Windows/Linux and passes the scenario set.
2. Zed and one JetBrains IDE pass the scenario set via ACP.
3. Neovim (community ACP plugin) passes the core scenarios.
4. User approval before any marketplace/registry publish.
