---
title: Checkpoints and rewind
description: How manthan saves the files each turn changes, and how /rewind puts the files and the conversation back.
sidebar:
  order: 14
---

:::note[Early release]
Keys may still change before the first release.
:::

With checkpoints on, manthan takes a **checkpoint** after every turn. `/rewind` goes back to one
of them: the files, the conversation, or both, as they were right after that turn.

## Turning them on

Checkpoints are off by default. Turn them on in `~/.manthan/config.toml`:

```toml
[checkpoints]
enabled = true
keep = 100                 # checkpoints kept per session; the oldest are dropped
max_file_bytes = 10485760  # larger files are not saved, so they cannot be rewound
```

or with `"checkpoints": true` in a [settings file](../settings/#settingsjson-permissions-per-user-and-project),
which wins over `config.toml`. They need the `git` program on the `PATH`; without it manthan
shows one warning and the session goes on without checkpoints.

## What is saved

Right before a file tool (`write`, `edit`) first changes a file in a turn, manthan saves the
file's content as it is then (or notes that it does not exist yet). At the end of the turn those
contents become the turn's checkpoint, together with the point the conversation had reached.

- Only files inside the project are saved. Files git ignores, untracked files and binary files
  are saved like any other.
- The executable bit is saved and put back.
- A file larger than `max_file_bytes` is not saved: rewinding past the turn leaves it as it is
  and says so.
- **Changes made by shell commands are not tracked.** A file a `bash` command changed or deleted
  is not put back. Use git for that.

The saved contents live in a separate git repository under
`~/.manthan/projects/<project>/checkpoints`, made with the `git` program. Your project's own
`.git` is never read or written: its branches, index, stash and history stay exactly as they
are.

## /rewind

`/rewind` lists the session's checkpoints, newest first:

```
checkpoints (newest first):
  1. 4s ago, 1 file: README.md
  2. 10m ago, 2 files: src/lib.rs, src/main.rs
  3. 1d ago, no file changes
```

`/rewind <n> [files|conversation|both]` goes back to checkpoint `n`, the state right after that
turn. `/rewind first [files|conversation|both]` goes back to **before the first turn** the
checkpoints cover: the state before the oldest checkpoint's turn, which is undone too (in a
session with every checkpoint kept, the start of the session). The scope is `both` when left
out.

| Scope | Files | Conversation |
|---|---|---|
| `files` | every file a later turn changed gets the content it had before that turn; files a later turn created are deleted | unchanged |
| `conversation` | unchanged | the model no longer sees the later turns |
| `both` | as `files` | as `conversation` |

After a rewind the checkpoints after the one you went back to are gone. The transcript on disk
keeps everything, and records the rewind, so a resumed session sees what the model saw. The
model is told with your next message which files changed under it (or, for `conversation`,
which files keep changes the conversation no longer shows), so it reads them again before
editing.

A rewind is refused while a turn runs.

## Esc Esc

With `[ui] double_esc_rewind = true`, pressing **Esc twice** on an empty input opens the
checkpoints as a list, newest first, each named by the message that started its turn:

```
┌ Rewind to the state after ──────────────────────────────────────────────┐
│› make the parser faster                       4s ago, 2 files           │
│  add a parser                                 10m ago, no file changes  │
│  (before the first message: undo every turn)                            │
│↑↓ choose · Enter rewind · Tab what to put back: files and conversation  │
└─────────────────────────────────────────────────────────────────────────┘
```

Enter rewinds to the highlighted row, Tab changes the scope, Esc closes the list. The last row
goes back to before the first message, like `/rewind first`.

`/rewind` can be switched off with `[ui] rewind_command = false`.

## Clients

Clients of the [app server](../app-server/) get a `checkpoint_created` event after each turn and
send `Op::Rewind` with a checkpoint id and a scope (`files`, `conversation` or `both`) for the
state after that checkpoint's turn, or `Op::RewindBefore` for the state before it (on the oldest
checkpoint: before the first turn); the agent answers with `rewound`, whose `before` field is
`true` for the second kind.
