---
title: Subagents and background tasks
description: Hand work to subagents with their own context, run commands and agents in the background, and schedule prompts while a session is open.
sidebar:
  order: 11
---

:::note[Early release]
Subagents and background tasks are off by default. Keys may still change before the first release.
:::

A **subagent** is a second agent that the model starts with the `task` tool. It begins with an
empty context, does one piece of work with its own tools, and returns only a short summary. The
main conversation stays small: a search through fifty files costs the main context one
paragraph.

## Switching it on

```toml
# ~/.manthan/config.toml
[subagents]
enabled = true            # the task tool and the agents
background_tasks = true   # background runs, send_message, monitor, bash in the background
scheduled_tasks = true    # the schedule tool
```

Every key is listed on [Settings](../settings/). An organisation can lower `max_parallel` with the
server flag `agent.subagents.max_parallel`.

## Agents

Two agents are built in:

| Agent | What it does |
|---|---|
| `general` | Multi-step work with the same tools as the main agent (the default). |
| `explorer` | Read-only exploration: only tools that change nothing, always in plan mode. |

Your own agents are Markdown files with front matter in `.manthan/agents/` of the project, in
`~/.manthan/agents/`, or in a plugin. A file replaces a built-in agent of the same name; a project
file wins over a user file.

```markdown
---
name: reviewer
description: Reviews code for bugs. Use after a change is made.
tools: read, grep, glob        # optional; default: every tool of the main agent
model: local/qwen3-8b          # optional; default (or "inherit"): the session's model
---
Review carefully. List each problem with its file and line.
```

The description tells the main model when to use the agent. The text below the front matter is
added to the subagent's system prompt. `/agents` lists every agent with its source, tools and
model.

## What a subagent may do

- **Permissions.** A subagent uses the session's permission rules and mode. The `task` call may
  ask for a narrower mode (`mode: "plan"` or `"default"`), never a wider one: a call asking for
  `bypass` from a `default` session is refused. In plan mode a subagent cannot change anything.
  When it needs an approval, you are asked in the terminal as usual.
- **Limits.** One run makes at most `max_steps` model calls. With `max_depth = 1` (the default) a
  subagent cannot start subagents; raise it to allow nesting. At most `max_parallel` subagents run
  at once; several `task` calls in one answer run side by side up to that number.
- **Interrupting.** Esc stops the main turn and every subagent it started.
- **Hooks.** When a subagent ends, the `SubagentStop` [hook](../hooks/) runs instead of `Stop`.
  A subagent is not a new session: `SessionStart` does not run for it.
- **Transcript.** The main transcript records the `task` call and the summary; the subagent's own
  steps are shown live under the call but not saved.

## Worktree isolation

With `isolation: "worktree"` the subagent works in its own `git worktree` on a new branch
`manthan/agent-…`, under `~/.manthan/worktrees/`. Your checkout is not touched. When the run ends
without changes, the worktree and its branch are removed; otherwise the summary names the folder
and branch so you can review and merge them. Needs a git repository with at least one commit and
`worktrees = true`.

## Background tasks

With `background_tasks = true`:

- `task` with `run_in_background: true` starts the subagent and returns a task id at once. The
  main agent is told the summary when the subagent ends. While it runs, `send_message` writes to
  it; the subagent reads the message before its next step.
- `bash` with `run_in_background: true` starts a command (a dev server, a watcher, a long build)
  and returns at once. The command goes through the same permission rules, and the
  [sandbox](../sandbox/) when it is on. The agent is told when it ends.
- `monitor` lists the session's tasks, or returns a task's new output and state. It can wait (up
  to 300 seconds) for the task to end or for a text to appear in its output.

At most `max_background_tasks` tasks run at once. Closing the session stops every task it
started.

## Scheduled prompts

With `scheduled_tasks = true` the model has a `schedule` tool: a prompt sent to the session once
after a delay (`after_seconds`) or repeatedly (`every_seconds`, at most `times` runs). Each run
starts a turn with the prompt, or joins the running turn. Schedules live only while the session is
open. Ask for one in plain words: "check the CI every 10 minutes, 6 times".

## Watching and stopping

Each subagent shows a line when it starts and when it ends, and its tool calls appear under the
`task` call while it works. Background tasks show a line when they start and end.

`/tasks` lists the session's tasks with their kind, state and exit code, and the subagents still
running. `/tasks kill <id>` stops one. Clients of the [app server](../app-server/) see the same
events (`subagent_started`, `subagent_completed`, `task_updated`) and stop a task with
`kill_task`.
