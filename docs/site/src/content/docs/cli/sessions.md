---
title: Sessions and memory
description: How the manthan agent stores sessions, resumes and forks them, and loads AGENTS.md instructions.
sidebar:
  order: 6
---

:::note[Coming in a later release]
Session storage and memory loading are implemented; the commands `manthan resume`,
`manthan sessions list` and `manthan sessions search` and the `/resume` command arrive with the
CLI.
:::

## Sessions

Every conversation is a session, saved as you go:

- the full transcript, one JSON object per line, in
  `~/.manthan/projects/<project>/sessions/<session id>.jsonl`;
- an index with full-text search in `~/.manthan/sessions.db`.

The files are readable only by you. You will be able to:

- **resume** a session where it stopped (`manthan resume [<session id>]`, `/resume`);
- **fork** a session from an earlier point and try something else;
- **list** and **search** past sessions (`manthan sessions list`, `manthan sessions search <words>`).

When a conversation gets long, older turns are summarised (goal, decisions, files changed,
to-dos) so the model keeps working; `/compact` does it on demand and `/clear` starts fresh. The
full transcript is always kept.

## Memory: AGENTS.md

Instructions the agent should always follow go in Markdown files it reads at the start:

| File | Applies to |
|---|---|
| `~/.manthan/AGENTS.md` | all your projects |
| `<project>/AGENTS.md` (and `<project>/CLAUDE.md`, for compatibility) | this project |
| `AGENTS.md` in a subfolder | loaded when the agent first works in that folder |

A line `@path/to/file.md` imports another file in place, relative to the importing file, up to
`context.max_import_depth` (5) levels deep. Imports from outside the project and your home
folder are refused, and so are secret files such as `.env`.
