# Manthan for VS Code

The Manthan coding agent in the editor. The extension starts `manthan app-server` and shows the
conversation in the Manthan side bar.

- **Chat** with streamed answers, the agent's plan, its tool calls and their live output.
- **Approvals** as quick picks: allow once, for the session, always in this project, edit a
  command before it runs, or deny with a note for the agent.
- **File changes** in the diff editor before they are written: accept or reject the file, or
  accept some hunks only (for the `write` and `edit` tools).
- **Context**: type `@` to mention a file; add the selection, the current file, the problems the
  editor reports, or the last terminal command and its output.
- **Status bar** with the model, the permission mode (click to change it) and the context use.
- **Sign in** to Manthan Server with the device flow (**Manthan: Sign In to Manthan Server**).

Works in VS Code 1.100 or later, and in editors built on it (VSCodium, Cursor, Windsurf). The
workspace must be trusted: the agent reads and edits files and runs commands.

## Settings

`manthan.binaryPath`, `manthan.extraArgs` and `manthan.enableAppServer` choose how the agent
starts (machine settings only, so a workspace cannot point them at another program).
`manthan.model` and `manthan.mode` set the model and permission mode of new conversations. The
other settings control diffs, context and the status bar; see **Settings → Extensions → Manthan**.

The full guide is in the Manthan documentation under *The manthan CLI → VS Code*.
