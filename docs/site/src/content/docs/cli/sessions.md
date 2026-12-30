---
title: Sessions and memory
description: How the manthan agent stores sessions, resumes and forks them, and loads AGENTS.md instructions.
sidebar:
  order: 7
---

## Sessions

Every conversation is a session, saved as you go:

- the full transcript, one JSON object per line, in
  `~/.manthan/projects/<project>/sessions/<session id>.jsonl`;
- an index with full-text search in `~/.manthan/sessions.db`.

The files are readable only by you. You can:

- **resume** a session where it stopped (`manthan --continue` or `-c` for the most recent one,
  `manthan --resume` or `-r` to choose from a list, `manthan --resume <session id>`,
  `manthan resume [<session id>]`, `/resume`, or `manthan exec --resume <session id> "<task>"`); an interrupted turn is kept and the next one
  continues from it, and the context meter shows how full the context was when the session
  stopped (a session saved by an older version fills it after its next turn);
- **list** and **search** past sessions (`manthan sessions list`, `manthan sessions search <words>`).

Forking a session from an earlier point is built into the engine but has no command yet.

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
