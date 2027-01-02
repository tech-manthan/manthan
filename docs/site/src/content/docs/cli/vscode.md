---
title: VS Code
description: The Manthan extension for VS Code, VSCodium, Cursor and Windsurf, installed from a .vsix file.
sidebar:
  order: 9.5
---

:::note[Early release]
The extension is not in a marketplace yet. Install it from a `.vsix` file built from the
repository. It talks to the agent through the [app-server](/docs/cli/app-server/) protocol 1.0.
:::

The extension runs the same agent as the `manthan` CLI, with the same configuration, providers,
permission rules and sessions, and shows it in a side bar panel. It starts `manthan app-server`
as a child process and talks to it over the process's standard input and output, so nothing
listens on the network.

It works in VS Code 1.100 or later and in editors built on it (VSCodium, Cursor, Windsurf). The
workspace must be trusted, because the agent reads and edits files and runs commands.

## Install from a .vsix

Each platform has its own package with the `manthan` binary inside, so nothing is downloaded
on first run:

| Package | For |
| --- | --- |
| `manthan-vscode-darwin-arm64-<version>.vsix` | macOS on Apple silicon |
| `manthan-vscode-darwin-x64-<version>.vsix` | macOS on Intel |
| `manthan-vscode-linux-x64-<version>.vsix`, `-linux-arm64-`, `-linux-armhf-` | Linux (glibc) |
| `manthan-vscode-alpine-x64-<version>.vsix`, `-alpine-arm64-` | Alpine Linux (musl) |
| `manthan-vscode-win32-x64-<version>.vsix`, `-win32-arm64-` | Windows |
| `manthan-vscode-universal-<version>.vsix` | any platform, using a `manthan` you installed yourself |

Install one from the command line:

```sh
code --install-extension manthan-vscode-darwin-arm64-0.1.0.vsix
```

or in the editor: **Extensions** view → **…** menu → **Install from VSIX…**. Cursor, Windsurf and
VSCodium have the same menu entry (`cursor`, `windsurf` and `codium` take the same command-line
flag).

### Build the packages

From a checkout of the repository, with Node.js 24.5 or later:

```sh
cargo build --release -p manthan-cli
just vscode-pack --target darwin-arm64 --binary target/release/manthan
```

The file lands in `extensions/vscode/dist-vsix/`. `--binaries <dir>` packs every platform found
as `<dir>/<target>/manthan` (or `manthan.exe`), and `--universal` packs one package without a
binary. Packing publishes nothing.

## First start

Open a folder, then click the Manthan icon in the activity bar. The panel starts the agent and
opens a new conversation in the first workspace folder.

- The agent needs a model. If you use Manthan Server, run **Manthan: Sign In to Manthan
  Server** from the command palette: it opens a terminal running `manthan login`, which shows a
  code to confirm in the browser (the [device flow](/docs/cli/sign-in/)). When it finishes,
  restart the agent when asked. Any other provider in `~/.manthan/config.toml` works too.
- The app-server is off in `config.toml` by default. The extension switches it on for the
  process it starts (setting `manthan.enableAppServer`); the process listens on its standard
  input and output only, so no other program can connect to it.

If the agent cannot start, the panel says why (for example, no model configured) and offers
**Restart**, **Sign in…** and **Show log**.

## What works

**Chat.** Answers stream in as the model writes them, with its reasoning folded away, each tool
call with its live output (commands print as they run), the plan list, and the files changed in
the conversation. Enter sends, Shift+Enter starts a new line. While a turn runs, the button
stops it (Escape does too); typing a message while it runs adds it to the running turn.
**New Conversation** and **Resume a Conversation…** are in the panel's title bar.

**Approvals.** When the agent asks before a command, an edit or a fetch, a quick pick offers:
allow once, allow for this session, always allow in this project (writes the suggested rule to
the project settings), edit the command before it runs, deny, or deny with a note the agent
reads. The panel shows a card for each waiting approval with **Allow**, **Deny** and **More…**,
so a dismissed quick pick is not lost. Questions from the agent or an MCP server come as quick
picks or input boxes in the same way.

**File changes.** A change the agent asks to make opens in the diff editor (setting
`manthan.approvals.openDiff`), the file on disk on the left and the proposed content on the
right. The editor title has **Accept This File**, **Reject This File** and, for changes with
more than one hunk, **Accept Some Hunks…**, which lists the hunks to tick. Partial acceptance
works for the `write` and `edit` tools; other changes are accepted or rejected whole. In the
**Accept edits** and **Bypass** modes nothing asks first: **Review Changed Files…** lists the
files the conversation changed and can restore the files of the last turn from its checkpoint.

**Context.**

| How | What the agent gets |
| --- | --- |
| Type `@` in the message | a list of matching workspace files; the chosen path is sent as a mention, and the agent reads the file |
| **Selection** button, or **Add Selection to Chat** in the editor's context menu | the selected lines with the file name and line numbers |
| **File** button, or **Add Current File to Chat** | the current file as a mention |
| **Problems** button | the problems VS Code reports, most severe first (settings below) |
| **Terminal** button | the last command that finished in a terminal and the end of its output |

Attachments show as chips above the message box until the message is sent; × removes one.
Terminal output needs VS Code's shell integration, which is on by default for bash, zsh, fish
and PowerShell.

**Status bar.** The model, the permission mode and how full the context window is. Click it to
change the mode (Plan, Ask, Accept edits, Auto, Bypass); the mode picker in the panel does the
same.

## Settings

Open **Settings → Extensions → Manthan**, or edit `settings.json`:

| Setting | Default | What it does |
| --- | --- | --- |
| `manthan.binaryPath` | empty | The `manthan` binary. Empty: the bundled one, else `manthan` on `PATH` |
| `manthan.extraArgs` | `[]` | Extra arguments after `manthan app-server` |
| `manthan.enableAppServer` | `true` | Switch the app-server on for the process the extension starts |
| `manthan.model` | empty | Model of new conversations as `<provider>/<model>`; empty uses `config.toml` |
| `manthan.mode` | `default` | Permission mode of new conversations |
| `manthan.approvals.openDiff` | `true` | Open the diff editor as soon as a file change is asked for |
| `manthan.context.includeSelection` | `false` | Attach the current selection to every message |
| `manthan.context.diagnosticsSeverity` | `warning` | Lowest severity **Problems** attaches (`error`, `warning`, `information`, `hint`) |
| `manthan.context.maxDiagnostics` | `50` | Most problems attached at once |
| `manthan.terminal.maxOutputLines` | `200` | Most lines of terminal output attached (the last ones) |
| `manthan.statusBar.enabled` | `true` | Show the status bar item |
| `manthan.trace` | `off` | `messages` writes every protocol message to the **Manthan** output channel |

`manthan.binaryPath`, `manthan.extraArgs` and `manthan.enableAppServer` are machine settings: a
workspace's `.vscode/settings.json` cannot change them, so opening a folder cannot make the
extension start another program. Changing them asks to restart the agent.

## Not there yet

- **Voice input** is not in the extension yet.
- **Sign-in** runs `manthan login` in a terminal; the panel has no sign-in screen of its own.
- **Per-hunk review after the fact**: in the modes that do not ask, a change can be reviewed
  against the content before it (when it was approved in this window) or through Git, and
  undone per turn, not per hunk.
- **Remote workspaces** (SSH, containers, WSL): the extension runs where the workspace is, so
  the binary must be there too; only local folders are tested.

## Troubleshooting

- **Show log** (or **Manthan: Show Log**) has the agent's start-up messages and errors. Set
  `manthan.trace` to `messages` to see every protocol message (they contain your code: do not
  post them publicly).
- *The manthan binary was not found*: set `manthan.binaryPath`, install the platform package,
  or put `manthan` on `PATH`.
- The agent stops with a configuration error: run `manthan status` in a terminal in the same
  folder; it checks the same configuration.
