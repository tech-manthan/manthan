---
title: More tools
description: The optional tools of the manthan agent (notebook edits, questions to you, web search, language servers and browser control), how to switch them on and how permissions apply.
sidebar:
  order: 6.7
---

:::note[Early release]
These tools are new. Each one is off until you switch it on in `~/.manthan/config.toml` under
`[tools]` (all keys are listed on the [Settings](/docs/cli/settings/) page).
:::

| Tool | Switch | What it does | Permission |
|---|---|---|---|
| `notebook_edit` | `notebook_edit = true` | Replaces, inserts or deletes one cell of a `.ipynb` notebook | an edit: `Edit(...)` rules apply, you see the cell's diff |
| `ask_user` | `ask_user = true` | Asks you one question, with optional choices, and waits | none (it only talks to you) |
| `web_search` | `web_search = true` and `web_search_url` | Searches the web through your search provider | network: `WebSearch(domain:host)` matches the provider's host |
| `lsp` | `lsp = true` and `[tools.lsp_servers.*]` | Diagnostics, go to definition, find references | a read of the file |
| `lsp_rename` | as `lsp` | Renames a symbol in every file of the project | an edit: you see the diff of every file first |
| `browser` | `browser = true` and `browser_cdp_url` | Opens pages, reads their text, clicks, types, takes screenshots | network: each new site asks; `Browser(domain:host)` rules |

## Notebook edits

`notebook_edit` takes `notebook_path`, `cell` (the cell's id, or its index from 0),
`new_source`, `cell_type` (`code` or `markdown`) and `edit_mode` (`replace`, `insert` or
`delete`). A replaced code cell loses its outputs, because they no longer match. The notebook is
written back the way Jupyter writes it, so only the changed cell shows up in `git diff`.

## Questions to you

With `ask_user` on, the model can stop and ask, for example "Tabs or spaces?" with the two
choices. In the terminal you answer in the prompt; in an app built on the app server the
question arrives as an `input_requested` event and is answered with `provide_input`. If you
decline, the model goes on with its own judgement. When nobody can answer (a headless run), the
model is told so and decides itself.

## Web search

The default provider is a SearXNG you run yourself:

```toml
[tools]
web_search = true
web_search_url = "http://127.0.0.1:8888"
```

Its `settings.yml` must allow the `json` format. With `web_search_provider = "server"` the
agent asks the Manthan Server you are signed in to (`POST /v1/agent/web_search`) with your API
key; your admin turns this on as in [Web search with SearXNG](../../admin/web-search-searxng/#5-search-for-the-coding-agent). A rule such as `"allow": ["WebSearch(domain:127.0.0.1)"]` stops the
question for each search.

## Language servers

Configure one server per language; the file extension picks it:

```toml
[tools]
lsp = true

[tools.lsp_servers.rust]
command = ["rust-analyzer"]
extensions = ["rs"]

[tools.lsp_servers.python]
command = ["pyright-langserver", "--stdio"]
extensions = ["py"]
```

A server starts the first time a tool needs it, in the project root, and runs until the session
ends. Manthan installs no language servers: use the ones on your `PATH`. Lines and columns the
model gives start at 1 and count characters. `lsp_rename` asks the server for the rename, shows
you the diff of every file it changes, and refuses a rename that would touch a file outside the
project or create, move or delete files.

## Browser control

Start Chrome (or another Chromium) with a DevTools port, preferably with its own profile:

```sh
"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
  --remote-debugging-port=9222 --user-data-dir="$HOME/.manthan/chrome-profile"
```

```toml
[tools]
browser = true
browser_cdp_url = "http://127.0.0.1:9222"
```

The tool opens one tab of its own. `navigate` accepts only `http` and `https` addresses, and its
permission target is the page's URL, so every new site asks unless a `Browser(domain:...)` rule
allows it. The other actions (`read_text`, `click`, `type`, `screenshot`) work on the page
already open. Screenshots reach the model as images. A click can follow a link to another site
without a new question; use a separate browser profile without your accounts.
