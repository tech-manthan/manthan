---
title: The manthan CLI
description: What the manthan coding agent is, what works today, and what is coming.
sidebar:
  order: 1
---

`manthan` is a coding agent for the terminal. You describe a task; it reads and searches your
project, edits files and runs commands, and **asks your permission** before it changes anything.
It uses a model on your Manthan Server, or optionally another provider.

:::note[Coming in a later release]
The agent is being built now. On `main`, the `manthan` binary only prints its version: the
terminal interface, `manthan exec`, `manthan login` and the commands below are not there yet.
The engine underneath (model providers, tools, permission rules, sessions and memory files) is
written and tested, and these pages describe how it is designed to be used. Each page says what
you can use today.
:::

## What it will do

- An interactive terminal interface (`manthan`) with streaming replies, a diff view for edits,
  an approval prompt for each change, `Esc` to interrupt, and `/` commands (`/help`, `/clear`,
  `/compact`, `/mode`, `/model`, `/permissions`, `/resume`).
- `manthan exec "<task>"` for scripts and CI, with `--output text|json|stream-json`. In `exec`
  nothing is asked: what the rules do not allow is refused.
- Built-in tools: `read`, `write`, `edit`, `glob`, `grep`, `bash`, `web_fetch` and `todo`.
- Sessions you can resume, fork and search.
- Project instructions from `AGENTS.md` files.

## Pages

- [Install](../install/)
- [Sign in and choose a provider](../sign-in/)
- [Modes](../modes/)
- [Permissions and rules](../permissions/)
- [Sessions and memory](../sessions/)
- [Settings files](../settings/)
