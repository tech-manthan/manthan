---
title: The manthan CLI
description: What the manthan coding agent is and what it does.
sidebar:
  order: 1
---

`manthan` is a coding agent for the terminal. You describe a task; it reads and searches your
project, edits files and runs commands, and **asks your permission** before it changes anything.
It uses a model on your Manthan Server, or optionally another provider.

:::note[Early release]
The CLI is new and has no prebuilt releases yet: you [build it from source](install/). Keys and
file formats may still change before the first release. Forking a session is in the engine but
has no command yet.
:::

## What it does

- An interactive terminal interface (`manthan`) with streaming replies, a diff view for edits,
  an approval prompt for each change, `Esc` to interrupt, and `/` commands (`/help`, `/clear`,
  `/compact`, `/context`, `/init`, `/mode`, `/model`, `/permissions`, `/resume`) in a menu that
  opens as you type `/`.
- `@` to mention a file (suggested as you type, its contents attached), `!` to run a shell
  command under the same permission rules, history kept per project with Ctrl+R search,
  multi-line input and Shift+Tab to change mode: [Keyboard and shortcuts](keyboard/).
- `manthan exec "<task>"` for scripts and CI, with `--output text|json|stream-json`. In `exec`
  nothing is asked: what the rules do not allow is refused.
- Built-in tools: `read`, `write`, `edit`, `glob`, `grep`, `bash`, `web_fetch` and `todo`.
- Sessions you can resume and search (`manthan resume`, `manthan sessions list|search`).
- Project instructions from `AGENTS.md` files.

## Pages

- [Install](install/)
- [Sign in and choose a provider](sign-in/)
- [Keyboard and shortcuts](keyboard/)
- [Modes](modes/)
- [Permissions and rules](permissions/)
- [Sessions and memory](sessions/)
- [Settings files](settings/)
