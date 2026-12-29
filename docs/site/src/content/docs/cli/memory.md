---
title: Memory
description: The instruction files manthan reads, organisation memory, the auto-memory directory and semantic recall.
sidebar:
  order: 15
---

:::note[Early release]
Keys may still change before the first release.
:::

Memory is text manthan puts in front of the model in every session. It comes from files you
write, from your organisation, and, if you turn it on, from notes the agent writes itself.
`/context` shows the tokens the next request sends, memory included.

## Instruction files

In this order:

1. **Organisation memory** (off by default, see below).
2. **User memory**: `~/.manthan/AGENTS.md` and `~/.manthan/MANTHAN.md`.
3. **Project memory**: `AGENTS.md`, `MANTHAN.md` and `CLAUDE.md` in the project root.
4. **Auto-memory index** (off by default, see below).
5. **Directory memory**: when a tool first reads or writes a file in a directory below the
   project root, the `AGENTS.md` or `MANTHAN.md` of that directory (and of the directories
   between it and the root) is added to that tool's result. `[context] directory_memory = false`
   turns this off.

A file can pull in another with `@path/to/file.md` on a line of its own, up to
`[context] max_import_depth` levels deep. A file that links outside the project is not read.
`/memory` opens the project's `AGENTS.md` in your editor.

## Organisation memory

An administrator of your Manthan Server can set the flag `agent.memory.org_memory` to text every
member's sessions should start with (where the staging cluster is, which tools to use). The CLI
reads it with the other server flags. It is used only when you turn it on:

```toml
[memory]
org_memory = true
```

## Auto memory

With auto memory on, the agent gets a `memory` tool to save facts across sessions: a preference
you stated, feedback on how to work, something about the project that is not obvious from the
code.

```toml
[memory]
auto_memory = true
index_max_bytes = 25600
```

(or `"autoMemory": true` in a settings file). Each fact is a Markdown file in
`~/.manthan/projects/<project>/memory/` with a `name` and a one-line `description`; `MEMORY.md`
lists them and is put in every session's context, cut at `index_max_bytes`. The agent reads a
fact's full text with the tool when it needs it, and can update or delete facts. The directory
is readable only by you. You can edit or delete the files yourself; the index is rewritten the
next time the agent saves or deletes a fact.

## Semantic recall

Recall finds notes related to each message you send and attaches the closest ones to it, so the
model sees them without every note being in the context. It needs an embeddings model on your
server (`POST /v1/embeddings`) and is off by default:

```toml
[memory]
semantic_recall = true
embedding_model = "manthan/<embedding model>"
recall_dirs = ["docs/notes"]   # Markdown folders, relative to the project root
recall_top_k = 3               # most notes attached to one message
recall_min_similarity = 30     # percent
recall_max_files = 200
```

Recall searches the auto-memory files and the `.md` files under `recall_dirs`, cut into
paragraphs. Each paragraph is embedded once; the vectors are kept in the session index by the
text's digest, so a later session embeds only what changed. A note is attached at most once per
session, as `<recalled-memory source="…">`. If the embeddings call fails, recall turns itself off
for the session with one warning and the session goes on.
