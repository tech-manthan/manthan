---
title: Web chat
description: Turn on the web chat, choose its features per plan, set how long chats are kept, and know where chats are stored and who can read them.
sidebar:
  order: 30
---

The web chat is a page of Manthan Server where people talk to the models of their plan, like
ChatGPT or Claude. It is part of the server binary and uses the same accounts, plans, models,
quotas and theme as the console.

## Turning it on

The chat is off until you turn on `features.web_chat_ui`. While it is off, the chat page answers
"not found" and every chat API route answers `403 feature_disabled`.

```bash
manthan-server --config <config> flags set features.web_chat_ui true
```

or in the config file:

```toml
[flags.features]
web_chat_ui = true
```

The page is at `{public_url}/chat`. To move it, set `ui.chat_base_path` (for example
`"/assistant"`). It must not be under the console's `ui.base_path` or a reserved path, and the
server refuses to start if it is. People who are not signed in are sent to the console's
sign-in page and come back to the chat afterwards.

## Features per plan

Each feature of the chat is its own flag, off by default. Turn on what everyone gets, then give
other plans more or less.

### In the console

Open **Settings → Web chat**. The table has one row per feature and one column for
**Everyone** plus one per plan:

1. In the **Everyone** column, turn on what every person should get. This sets the flag's value
   (the same as **Use this value** on the flag's own page).
2. In a plan's column, change a feature for that plan only. The console saves this as a flag rule
   that matches just that plan, described as "Set on the web chat page". The cell then says
   **Differs from everyone**.
3. To give the plan the same as everyone again, set the cell back to the **Everyone** value: the
   plan's rule is removed.

The page reads and writes the same values and rules as **Settings → Feature flags**, so both
pages always agree. A cell shows **By another rule** when some other rule decides the value for
that plan, for example one that matches several plans or a rule from the config file; change
that rule on the flag's page (the link in the cell opens it). **Some people differ by rule**
means a rule that also matches on roles, people or a percentage gives some people of the plan
another value. A warning at the top says when `features.web_chat_ui` is off.

### With flag rules

The same works without the page: **Settings → Feature flags**, open the flag, **Add rule**, match
on **plans**, or put the rules in the config file:

| Flag | What it adds |
|---|---|
| `chat.projects.enabled` | Projects with shared instructions and files |
| `chat.search.enabled` | Searching chats by title and content |
| `chat.export.enabled` | Exporting a chat as Markdown or JSON |
| `chat.branches.enabled` | Editing a message and answering again, with versions |
| `chat.custom_instructions.enabled` | A personal note that goes with every chat |
| `chat.slash_commands.enabled` | `/summarise`, `/translate` and the other commands |
| `chat.quota_meter.enabled` | Today's tokens against the plan, under the person's name |
| `chat.uploads.enabled` | Attaching files (through the Files API, so `features.files` must be on too) |
| `chat.share.org.enabled` | Links that only members of the organisation can open |
| `chat.share.public.enabled` | Links that anyone can open without signing in |
| `chat.tools.web_search.enabled` | The web search tool (it also needs a provider, see [Web search with SearXNG](../web-search-searxng/)) |
| `chat.tools.fetch_page.enabled` | Reading a web page the person or the model names |
| `chat.tools.run_code.enabled` | Running Python and JavaScript in a sandbox (it also needs the sandbox image, see [Running code in the chat](../run-code/)) |
| `chat.tools.mcp.enabled` | Tools of the MCP servers you added (see [MCP connectors](../mcp-connectors/)) |
| `chat.artifacts.enabled` | The side panel for long code, HTML, SVG and documents, with versions |
| `chat.voice.mode` | Voice input: `off`, `server` (your own transcription model, see [Transcription](../transcription/)) or `browser` (the browser's own speech service, which may send audio to the browser's vendor) |
| `chat.memory.enabled` | Memory. Each person must still turn it on for themselves |
| `features.reasoning_content` | Shows the model's thinking above its answers, for models that think |

For example, projects and uploads for the `team` plan only:

```toml
[[flags.rules]]
flag = "chat.projects.enabled"
match = { plans = ["team"] }
value = true

[[flags.rules]]
flag = "chat.uploads.enabled"
match = { plans = ["team"] }
value = true
```

The models a person can pick are those their plan allows (`models.<name>.allowed_plans`), and
every answer counts against the plan's quotas exactly like an API request.

## Where chats are stored

Chats, messages, projects, share links, artifacts and memory are stored in the server's
database (SQLite or Postgres), so your normal [backups](../backups/) include them. Attached
files are stored by the Files API in `files.dir`.

When `privacy.log_prompts` is on, what people send is also written to the server log. The chat
then shows a notice under the sidebar, and **Settings → Data controls** says that logging is on.

## Organisations

A chat, project or file made while an organisation is selected belongs to the organisation:

- Only members can use it. The server checks membership on every request, so someone who leaves
  gets "not found" for the organisation's chats at once, including links shared in the
  organisation.
- Owners and admins of the organisation can list, read and export its chats, projects and files,
  including those of people who left. They first choose the organisation in the chat's
  organisation menu. Each such read is written to the audit log as `org.content.read`.
- Nobody else can, including the admins of other organisations.

Personal chats, made with no organisation selected, belong to the person alone.

## How long chats are kept

`chat.retention` deletes chats that were not changed for the given time, with their messages,
artifacts and links. The default `0s` keeps them until people delete them.

```bash
manthan-server --config <config> flags set chat.retention '"90d"'
```

The server checks every ten minutes. People see the time under **Settings → Data controls**.
