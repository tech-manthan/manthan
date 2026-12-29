---
title: Keyboard and shortcuts
description: The manthan terminal interface's commands menu, @ file mentions, ! shell commands, history search, multi-line input and every key.
sidebar:
  order: 4
---

:::note[Early release]
Keys and settings may still change before the first release.
:::

Everything on this page can be switched off with a `[ui]` setting in `config.toml`, a
`MANTHAN_CLI_UI__*` environment variable, or `--set ui.<key>=<value>` for one run. All of them
are on by default; the [settings](#settings) are listed at the end. More features with their
own switches, off by default (Esc Esc to rewind, `#` notes, the plan panel, vim keys, key
bindings, themes, images, notifications, the status line), are on
[Terminal features](../terminal/).

## The commands menu

Type `/` at the start of the input and a menu opens above it with every command and what it
does. It narrows as you type: names that start with what you typed come first, then names that
contain it, then names that have its letters in order (`/pms` finds `/permissions`).

| Key | In the menu |
|---|---|
| Up / Down | choose; the menu shows eight rows at a time and scrolls through the rest (it wraps around) |
| Tab | complete the highlighted entry (adds a space when the command takes an argument) |
| Enter | pick it, and run it when nothing more is needed |
| Esc | close the menu (it opens again when you type) |

After some commands the menu lists their argument:

- `/model ` lists the models your providers offer (the current one first). The list is fetched
  in the background when the interface starts, so typing never waits for it.
- `/mode ` lists the four [modes](../modes/), the current one first.
- `/resume ` lists this project's recent sessions with the title of each (its first prompt).

Picking an argument with Enter runs the command, so `/mo`, Tab, `pl`, Enter switches to plan
mode. `/copy ` suggests `all`, and `/config ` suggests `set` and the setting groups.

Aliases (`/usage`, `/reset`, `/settings`, `/?`, `/exit`) are suggested once you type them.

## Commands

Every command, with what it shows and its arguments, is described on
[Slash commands](../commands/). In short:

| Command | What it does |
|---|---|
| `/clear` (`/reset`) | forget the conversation (the transcript stays on disk) |
| `/compact [instructions]` | summarise older turns now |
| `/context` | context used against the model's window |
| `/cost` (`/usage`) | tokens this session, your plan's limits and today's use |
| `/resume [session id]` | list this project's sessions or resume one |
| `/rename <title>` | name this session |
| `/export [file]` | write the conversation to a Markdown file |
| `/copy [all]` | copy the last answer (or all) to the clipboard |
| `/quit` (`/exit`) | leave (also Ctrl+D on an empty input) |
| `/model [provider/model]` | list models or switch |
| `/mode [plan\|default\|accept-edits\|bypass]` | show or set the permission mode |
| `/permissions` | the active rules and where each comes from |
| `/config` (`/settings`) `[prefix \| set <key> <value>]` | settings and where each comes from; set a `[ui]` key |
| `/init` | have the agent write `AGENTS.md`, the project instructions |
| `/memory` | edit `AGENTS.md` in your editor |
| `/diff` | uncommitted changes and untracked files |
| `/review [branch\|commit\|range]` | have the agent review changes (default: uncommitted) |
| `/status` | server, login, model, mode, session, settings |
| `/login [server-url]` | log in to Manthan Server |
| `/logout` | log out of the server |
| `/help` (`/?`) | commands and keys |
| `/doctor` | check the server, login, model, config and git |
| `/terminal-setup` | make Shift+Enter add a new line in your terminal |
| `/version` | the CLI's version |
| `/release-notes` | what is new and where the docs are |
| `/bug` | how to report a problem |
| `/mcp [login <server>]` | MCP servers, their state and tools; sign in to one |
| `/sandbox` | the OS sandbox: files, network, proxy, refused hosts |

`/init` sends the agent a task: look at the project (layout, build and test commands,
conventions) and write a short `AGENTS.md` at the project root, or improve the one that is
there. `AGENTS.md` is the file the agent loads into every session
([Sessions and memory](../sessions/)). It edits through the usual approval prompt.

`/context` shows how many tokens the next request would send (system prompt, tools, project
instructions and the conversation together) against the model's context window, the share used,
and the point at which older turns are summarised (`context.compact_percent`). Before the first
message it shows the window the provider reports. The total is not yet broken down by part.

## `@` file mentions

Type `@` anywhere in a message and the menu suggests files under the working directory,
narrowed as you type (by file name first, then by path). Tab or Enter inserts the path, such as
`@src/main.rs`, and does not send the message.

When the message is sent, the agent attaches the contents of each mentioned file (a folder: its
listing). Each mention is checked like a `read` of that path, so a file a deny rule protects
(`.env`, keys) is not attached.

The list comes from a background walk that starts with the interface. It follows `.gitignore`
and `.ignore`, leaves out hidden files and the `.git`, `target` and `node_modules` folders, and
skips files that look like secrets while `tools.search_skip_sensitive` is on. It stops at
`ui.file_index_limit` files (20,000) so a very large repository stays responsive.

## `!` shell commands

Start the input with `!` to run a shell command yourself: `!git status`, `!cargo test`. The
command runs through the agent's own `bash` tool, after the **same permission check** as the
agent's commands:

- a deny rule refuses it, and plan mode refuses commands;
- where the rules ask, the approval prompt opens (`y` once, `s` session, `a` always, `n` deny,
  `e` edit first);
- an allow rule (such as `Bash(git status:*)`) lets it run without asking.

The output is shown like a tool call, and it is sent to the model **with your next message**,
so you can run something and then ask about it. The `!` commands of a session share one shell,
so `!cd sub` carries over to the next `!` command (not to the agent's commands, which have their
own shell).

## History

Up and Down step through what you sent before. The history is kept per project in the CLI's
folder (`~/.manthan/projects/<project>/input-history.jsonl`, readable only by you), up to
`ui.history_size` entries (1,000). A line that looks like it holds a key, token or password
(`sk-…`, `ghp_…`, `token=…`, `Authorization: Bearer …`, a long random string) is never saved.

**Ctrl+R** searches the history: type part of an earlier line and the newest match is shown;
Ctrl+R again goes to an older match. Enter (or any arrow) keeps the match in the input to edit or
send; Esc puts back what you had.

## Multi-line input

| Key | Effect |
|---|---|
| Enter | send |
| Shift+Enter | new line, in terminals with the kitty keyboard protocol (kitty, WezTerm, Ghostty, foot and others); elsewhere it sends unless you map it (`/terminal-setup` says how) |
| `\` then Enter | new line, in every terminal (the backslash is removed) |
| Alt+Enter, Ctrl+J | new line |

Pasted text keeps its line breaks. A paste of `ui.paste_collapse_lines` lines (10) or more shows
as `[pasted 42 lines]` in the input, so the input box stays small, and is sent in full.

## Modes

**Shift+Tab** cycles the permission mode: `default` → `accept-edits` → `plan` → `default`. The
mode is shown at the left of the status line. Cycling never selects `bypass`, even when it is
allowed: that takes `/mode bypass` and `MANTHAN_CLI_ALLOW_BYPASS=1` ([Modes](../modes/)).

## All keys

| Key | Effect |
|---|---|
| Enter | send (while the agent works: add to the running turn) |
| Shift+Enter, Alt+Enter, Ctrl+J, `\` Enter | new line |
| `/` | commands menu |
| `@` | mention a file |
| `!command` | run a shell command |
| Tab | complete the highlighted suggestion |
| Esc | close the menu; on an approval prompt deny and stop the turn; else interrupt the agent; else clear the input |
| Shift+Tab | next mode |
| Up / Down | menu choice, or input history |
| Ctrl+R | search the history |
| Ctrl+A / Ctrl+E | start / end of the input |
| Ctrl+U | clear the input |
| PgUp / PgDn | scroll the conversation |
| Ctrl+C | interrupt; on an empty input press twice to quit |
| Ctrl+D | quit (empty input) |
| Ctrl+O | show or hide the model's thinking (and folded tool output) |

A question from the agent opens a box above the input: Up/Down and Enter (or 1 to 9) pick a
choice, typing writes an answer, Esc declines ([Terminal features](../terminal/#questions-from-the-agent)).

The status line under the input reminds you of the keys that apply: the menu's keys while it is
open, the search keys during Ctrl+R, and that a `!` line runs in your shell. On a narrow terminal
it leaves out whole parts, least needed first (plan, turn usage, context meter, key hint, mode
cycle), and never cuts a word.

Answers are drawn as Markdown: headings, lists (wrapped rows keep their indent), task boxes,
code blocks, tables with aligned columns, and links with their address after the text. Tabs in
tool output are shown as spaces and other control characters as visible symbols, so command
output cannot move the cursor or change colours.

A thinking model's reasoning shows as "Thinking…" while it streams and folds to "Thought" once
the answer starts (Ctrl+O opens it). This works both when the server sends the reasoning
separately and when it is left in the answer between `<think>` and `</think>`.

## Settings

In `~/.manthan/config.toml` under `[ui]`. Every key also takes `MANTHAN_CLI_UI__<KEY>` (for
example `MANTHAN_CLI_UI__SHELL_MODE=false`) and `--set ui.<key>=<value>` on the command line,
which wins.

| Key | Default | Effect |
|---|---|---|
| `suggestions` | `true` | the `/` menu and the argument lists after `/model`, `/mode`, `/resume` |
| `file_suggestions` | `true` | `@` suggests files |
| `file_index_limit` | `20000` | most files indexed for `@` |
| `mode_cycle` | `true` | Shift+Tab cycles the mode |
| `save_history` | `true` | keep the input history across sessions |
| `history_size` | `1000` | most history entries per project |
| `multiline` | `true` | Shift+Enter and `\` Enter add a line (Alt+Enter and Ctrl+J always do) |
| `paste_collapse_lines` | `10` | collapse a paste of this many lines or more; `0`: never |
| `approval_key_delay_ms` | `500` | keys count as an approval answer only after the keyboard was quiet this long; `0`: at once |
| `shell_mode` | `true` | `!` runs a shell command (off: a `!` line is an ordinary message) |
| `init_command` | `true` | the `/init` command |
| `context_command` | `true` | the `/context` command |
| `status_command` | `true` | the `/status` command |
| `cost_command` | `true` | the `/cost` (`/usage`) command |
| `doctor_command` | `true` | the `/doctor` command |
| `config_command` | `true` | the `/config` (`/settings`) command |
| `export_command` | `true` | the `/export` command |
| `copy_command` | `true` | the `/copy` command |
| `diff_command` | `true` | the `/diff` command |
| `review_command` | `true` | the `/review` command |
| `memory_command` | `true` | the `/memory` command |
| `rename_command` | `true` | the `/rename` command |
| `rewind_command` | `true` | the `/rewind` command |
| `login_command` | `true` | the `/login` and `/logout` commands |
| `mcp_command` | `true` | the `/mcp` command |
| `sandbox_command` | `true` | the `/sandbox` command |

The switches of [Terminal features](../terminal/) (`double_esc_rewind`, `memory_shortcut`,
`todo_panel`, `collapse_tool_output`, `syntax_highlight`, `status_git_branch`, `status_quota`,
`status_line_command`, `status_line_refresh_ms`, `paste_images`, `vim_mode`, `keybindings`,
`theme`, `notify_after_secs`) are described there.
