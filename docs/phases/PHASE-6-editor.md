# Phase 6 — Manthan Editor (rscode fork)

**Goal:** a native, fast desktop editor — VS Code-compatible (settings, keybindings, extensions) — with Manthan Agent built in as a first-class panel, shipped as signed installers with auto-update for macOS, Windows and Linux.

**Entry criteria:** Phase 4 done. (Can run in parallel with Phase 5.)
**Read first:** ARCHITECTURE-PLAN §2.1, §2.3; rscode's own `ARCHITECTURE.md`, `AGENTS.md`, `CONTRIBUTING.md` (https://github.com/rokartur/rscode) — follow its invariants.
**Detail level:** coordinator expands to checklists at phase start; rscode moves fast, so re-check its state first.

---

![PHASE-6-editor diagram 1](img/PHASE-6-editor-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    K["6.0 Fork strategy decision<br/>+ build on all 3 OSes"] --> A & B & C
    A["6.A Rebrand + product config + Open VSX"]
    B["6.B Native agent panel (GPUI)"]
    C["6.C Inline diff review + editor integration"]
    A & B & C --> D["6.D Release pipeline: sign, notarize, update"]
    D --> V["6.V Verification"]
```

</details>

### 6.0 Fork strategy — coordinator + user
- Fork `rokartur/rscode` (Apache-2.0: keep LICENSE and NOTICE, add our NOTICE entries).
- **Decided (user, 2026-12-25): a separate repo**, consuming `manthan-app-server` as a crate (rscode is very large and has its own tooling). The user created it: `tech-manthan/manthan-editor` (private, empty). Pushing the fork there still needs the user's go-ahead at the start of this phase.
- Set up regular upstream merges (weekly), keeping our changes in clearly separated modules to reduce conflicts.
- Verify it builds and passes its own checks on macOS, Linux, Windows before changing anything.
- **Decided (user, 2026-12-25): stay with rscode, for its speed** (a VS Code fork was offered as the alternative and declined). Condition from the user: check it entirely on our own machines first, with full regression testing, before any Manthan change goes in. This step is a gate:
  - Build upstream rscode from source on macOS (this Mac), Linux and Windows; run its own test suites; record results.
  - A written regression suite for the editor, kept in the fork and run in CI on all three systems and before every upstream merge: open/edit/save/undo on large and many files, search and replace across a project, multi-cursor, split panes, terminal, git view and diffs, settings and keybindings, themes, language servers (Rust, Python, TypeScript), debugger, a set of popular Open VSX extensions (rust-analyzer, Python, ESLint, GitLens, Prettier, a theme), sleep/wake, external monitor and window resizing, crash-free soak run of several hours.
  - Performance baseline recorded (start-up time, memory, typing latency, large-file open) so later changes can be compared.
  - Every failure is logged with steps and logs, checked against upstream issues, and fixed or reported upstream. The phase continues only when the suite is green on macOS, and the report shows the results to the user.
- **Confirmed (user, 2026-12-25): rscode, final.** Microsoft's store and its closed extensions (Pylance, C/C++, Remote-SSH, Dev Containers, Live Share, C# Dev Kit, Copilot) cannot be used by any non-Microsoft editor, a VS Code fork included. So Manthan Editor ships its own set of the extensions developers need: open replacements from Open VSX (basedpyright, clangd, Open Remote SSH, open devcontainer tools, and the open-source Microsoft ones such as Python, Jupyter, ESLint, Docker), offered as a recommended pack on first run, and our own extension where no good open one exists. The regression suite covers every extension in the pack.
- Also noted: the user reports that rscode breaks on their Mac. So before forking: run the current rscode on the user's Mac, list every crash or broken feature (with logs), check upstream issues, and fix or report each one; Manthan Editor must be stable on macOS before anything else in this phase. If rscode cannot be made stable on macOS in reasonable time, bring the fallback (fork the open-source VS Code, Code-OSS, MIT) back to the user; it stays a fallback only.

### 6.A Rebrand + product config — owns product files in the fork
- Name, icons, `product.json` overlay, user-data dir `~/.manthan-editor`, URL handlers, Open VSX gallery (Microsoft's Marketplace terms don't allow third-party editors).
- Settings import from VS Code.

### 6.B Native agent panel — owns new workbench part in the fork
- GPUI view following rscode invariants (models without GPUI, workbench owns state, every action is a command, UI thread never blocks).
- Talks to Manthan Agent in-process (crate) or via app-server over a unix socket.
- Chat, streaming, approvals, plan view, todo list, session list/resume, model and mode pickers, token meter, MCP/skills/plugins management views.
- **Voice input** in the agent panel (user decision 2026-12-25): server-side or local transcription, as in the chat app.
- Designs: canvas section 17b.

### 6.C Inline diff review + integration
- Agent edits appear as reviewable inline diffs in editor groups (accept/reject per hunk/file), multi-file change overview, checkpoints/rewind UI.
- Context from the editor: selection, open files, diagnostics, terminal output.
- Inline completions (optional, behind a flag) using `manthan-fast`.

### 6.D Release pipeline
- macOS: Developer ID signing + notarization (needs the user's Apple Developer account — ask).
- Windows: code signing (certificate needed — ask), MSI/Inno installer.
- Linux: AppImage, .deb, .rpm, Flatpak optional.
- Auto-update channel (rscode's updater), release notes, crash reporting **off by default** (no telemetry).

## Exit criteria
1. Editor builds and runs on all three OSes; rscode's own checks still pass.
2. A popular set of VS Code extensions (e.g. rust-analyzer, Python, ESLint, GitLens) work as in rscode.
3. Agent panel passes the Phase 5 scenario set natively.
4. Signed, notarized installers produced by CI; auto-update from version N to N+1 works.
5. User approval before any public release.
