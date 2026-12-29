---
title: Custom commands
description: Your own slash commands for the manthan agent, written as Markdown prompts.
sidebar:
  order: 11
---

:::note[Early release]
Custom commands are off by default. Keys may still change before the first release.
:::

A custom command is a Markdown file whose text is sent to the model when you type its name.

```toml
[commands]
enabled = true
shell_expansion = true         # false: !`cmd` lines are sent as written, never run
```

## Where commands are found

- `<project>/.manthan/commands/**.md`: the project's (commit them to share them)
- `~/.manthan/commands/**.md`: yours, in every project
- each enabled [plugin](../plugins/)'s `commands/`, named `/<plugin>:<name>`

The file name is the command's name (`review.md` is `/review`); subfolders group commands in the
menu. Built-in commands win over custom ones of the same name, and a project's command wins over
yours. Custom commands show in the `/` menu with their description, and `/skills` lists them.

## The file

```markdown
---
description: Fix a GitHub issue
argument-hint: <issue number>
allowed-tools: ["Bash(gh issue view:*)", "Read"]
model: manthan/<model name>
disable-model-invocation: false
---
Fix issue $1. Everything you typed after the command: $ARGUMENTS

Current branch:
!`git branch --show-current`

Follow the conventions in @CONTRIBUTING.md
```

All front-matter keys are optional:

- `description`: shown in the menu (else the first line of the text).
- `argument-hint`: shown in the menu; Enter on such a command waits for its arguments.
- `allowed-tools`: [permission rules](../permissions/) allowed without asking for that turn
  (never past a deny rule; ignored for an untrusted project's commands).
- `model`: `<provider>/<model>` for that turn only.
- `disable-model-invocation: true`: the model may not use this command by itself (otherwise it can,
  through the `skill` tool, without the `!` lines).

In the text:

- `$ARGUMENTS` is everything after the command, `$1` … `$9` its words. A command without either
  gets the arguments appended as `ARGUMENTS: …`.
- `@path` attaches that file, like typing it in a message (only when the file exists; the same
  permission check as a `read` applies).
- A line `` !`cmd` `` runs `cmd` before the text is sent, through the same permission rules as a
  `bash` call (you are asked where a rule asks), and its output replaces the line.

The text is sent as a normal message, so [hooks](../hooks/) for `UserPromptSubmit` see what you
typed (`/fix 42`).
