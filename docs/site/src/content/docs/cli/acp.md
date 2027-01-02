---
title: Editors (ACP)
description: Use Manthan as the agent in Zed, JetBrains IDEs, Neovim and Emacs through the Agent Client Protocol.
sidebar:
  order: 9
---

`manthan acp` runs the agent for editors that speak the
[Agent Client Protocol](https://agentclientprotocol.com) (ACP): Zed, JetBrains IDEs with AI
Assistant, and plugins for Neovim and Emacs. The editor starts `manthan acp` itself and talks
to it over stdin and stdout. You do not run it by hand.

:::note[Early release]
Manthan speaks ACP version 1. Editors that support ACP version 1 work with it.
:::

## Before you start

1. [Install](../install/) `manthan` and make sure the editor can find it. Editors started from
   the Dock or Start menu often do not see your shell's `PATH`, so give the full path
   (`which manthan` prints it).
2. Sign in or configure a model once in a terminal (`manthan login`, or `model` in
   `~/.manthan/config.toml`). `manthan acp` uses the same config, credentials, settings files
   and session store as `manthan`.
3. Open the project in a terminal with `manthan` once and trust it, or the project's own
   settings, hooks and MCP servers stay off (see [Permissions](../permissions/)).

Global flags work as usual, so you can pass them in `args`, for example
`["--model", "<provider>/<model>", "acp"]` or `["--mode", "accept-edits", "acp"]`.

## Zed

Add Manthan to `agent_servers` in Zed's `settings.json` (**Zed > Settings > Open Settings**):

```json
{
  "agent_servers": {
    "Manthan": {
      "type": "custom",
      "command": "/usr/local/bin/manthan",
      "args": ["acp"],
      "env": {}
    }
  }
}
```

Open the Agent Panel, click **+** and choose **Manthan**. Older Zed releases do not know
`"type"`; leave it out there.

## JetBrains IDEs

AI Assistant reads agents from `~/.jetbrains/acp.json`:

```json
{
  "agent_servers": {
    "Manthan": {
      "command": "/usr/local/bin/manthan",
      "args": ["acp"]
    }
  }
}
```

Restart the IDE (or reload the AI Assistant settings), open the AI chat and pick **Manthan**
from the agent list.

## Neovim and Emacs

Plugins that act as ACP clients start an agent from a command and arguments. Give them
`manthan` with the argument `acp`. For example, in [avante.nvim](https://github.com/yetone/avante.nvim):

```lua
require("avante").setup({
  provider = "manthan",
  acp_providers = {
    manthan = { command = "manthan", args = { "acp" } },
  },
})
```

[CodeCompanion.nvim](https://github.com/olimorris/codecompanion.nvim) and, for Emacs,
[agent-shell](https://github.com/xenodium/agent-shell) take the same command and arguments in
their own ACP agent settings; see each plugin's documentation for the exact keys.

## What works

- **Chat and streaming**: answers and the model's thinking stream into the editor.
- **Prompt content**: text, files you attach or mention (`@file`), pasted snippets with their
  source, and images (if the model accepts images).
- **Tool calls**: each call shows with a title, its kind (read, edit, run, search, fetch), the
  files it touches (click to open them) and live output. Edits and new files show as diffs.
- **Permissions**: when Manthan's [permission rules](../permissions/) ask, the editor shows a
  prompt with four choices: *Allow*, *Allow for this session* (remembered as a session rule), *Deny* and *Deny for this session* (that rule is denied
  without asking until the session ends). Dismissing the prompt denies.
- **Stop**: the editor's stop button interrupts the turn; a running command is stopped.
- **Plans**: the agent's todo list shows as the editor's plan.
- **Modes, model and thinking**: the session's settings offer the [permission
  modes](../modes/) (Ask, Accept edits, Plan, and Auto or Bypass when they are allowed), every
  model your providers list, and the thinking level.
- **Slash commands**: `/compact [what to keep]`, `/rename <title>` and your
  [custom commands](../custom-commands/) and MCP prompts appear in the editor's command menu.
- **History**: past sessions list in the editor and load back with the whole conversation
  replayed. They are the same sessions `manthan --resume` shows.
- **Context usage**: the editor shows how full the context window is.
- **MCP servers from the editor**: servers the editor passes along (stdio, HTTP and SSE) are
  added to the session with `[mcp] enabled = true`, under your `allowedMcpServers` and
  `deniedMcpServers` lists. One with the name of one of your servers replaces it.

## What does not work yet

- **Unsaved editor buffers**: Manthan reads and writes files on disk itself (this keeps its
  checkpoints, file-change checks and sandbox in charge), so it does not see changes you have
  not saved. Save before you ask.
- **The editor's terminal**: commands run in Manthan's own shell (inside the sandbox when it is
  on), and their output shows in the tool call rather than in an editor terminal.
- **Questions from the agent**: the `ask_user` tool and MCP questions are answered "no answer"
  for now; the model goes on without them.
- **Audio** in prompts is not sent to the model (a short note says so).
- **Subagents, hooks and checkpoints** work but are not shown in the editor. Use `/rewind` in
  the terminal (`manthan --resume`) to go back to a checkpoint.
- **Sign-in from the editor**: sign in with `manthan login` in a terminal.

## Troubleshooting

- The agent never starts: use the full path to `manthan` in the editor's settings, and check
  that `manthan --version` works in a terminal.
- "no model selected": run `manthan login`, set `model` in `config.toml`, or add
  `"--model", "<provider>/<model>"` before `"acp"` in `args`.
- Logs go to stderr, which most editors show in their agent or ACP log view. Set
  `"env": {"RUST_LOG": "manthan=debug"}` for more detail. stdout carries protocol messages only.

## The ACP registry

Editors can also install agents from the ACP agent registry. Manthan is not listed yet; it is
added once the project publishes releases. Until then, use the settings above.
