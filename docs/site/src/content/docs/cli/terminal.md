---
title: Terminal features
description: Questions from the agent, Esc Esc to rewind, # memory notes, the plan panel, folded tool output, syntax colours, the status line, images, vim keys, key bindings, themes and notifications in the manthan terminal interface.
sidebar:
  order: 5
---

:::note[Early release]
Keys and settings may still change before the first release.
:::

These features change how the terminal interface behaves, so each has its own `[ui]` switch in
`~/.manthan/config.toml` and is **off by default** (questions from the agent, `/mcp` and
`/sandbox` are always there). Turn one on for a single run with `--set ui.<key>=true`.

```toml
[ui]
double_esc_rewind = true
memory_shortcut = true
todo_panel = true
collapse_tool_output = true
syntax_highlight = true
status_git_branch = true
status_quota = true
paste_images = true
vim_mode = true
keybindings = true
theme = "dark"            # dark, light or high-contrast
notify_after_secs = 30
```

## Questions from the agent

When the agent needs a decision from you (the `ask_user` tool, switched on with
`[tools] ask_user = true`) or an [MCP server](../mcp/) asks for input, a box opens above the
input:

```
┌ The agent asks ─────────────────────────────────┐
│Which database should the service use?           │
│› 1. sqlite                                      │
│  2. postgres                                    │
│  3. type an answer                              │
│↑↓ choose · Enter or 1-9 pick · Esc decline      │
└─────────────────────────────────────────────────┘
```

| Key | Effect |
|---|---|
| Up / Down, Enter | pick a choice |
| 1 to 9 | pick that choice at once |
| typing | write your own answer (when the question has no choices, or on the last row) |
| Esc | decline: the agent goes on without an answer (while typing: back to the choices) |
| Ctrl+C | cancel the question and stop the turn |

An MCP server can ask for a small form: the box asks one field at a time, says which are
required, and checks numbers and yes/no fields before sending. Several questions wait in turn;
the title shows `(1 of 2)`. Keys typed in the first moments after a box opens are not taken as
an answer (`ui.approval_key_delay_ms`, as for approvals).

`manthan exec` never shows questions: there the agent is told nobody can answer, and MCP
servers' questions are declined.

## Esc Esc: rewind to an earlier message

`ui.double_esc_rewind`. With [checkpoints](../checkpoints/) on, press **Esc twice** on an
empty input (when no turn runs) and a list of the session's checkpoints opens, newest first,
each named by the message that started its turn. Enter goes back to the state right after
that turn; **Tab** chooses what is put back (files and conversation, conversation only, files
only). The last row, *before the first message*, undoes every turn the checkpoints cover.

## `#` notes to the project memory

`ui.memory_shortcut`. A message that starts with one `#`, such as
`# run the tests with --locked`, is not sent to the model: it is added as a list item to
`AGENTS.md` at the project root (the file `/memory` opens; it is created when missing). The
agent reads it from the next session. `## heading` is still an ordinary message.

## Plan panel

`ui.todo_panel`. When the agent keeps a plan (the `todo` tool), the list stays above the input:
done items are ticked, the one in progress is marked, and a long list shows the rows around
it. **Ctrl+T** hides and shows the panel. Without the switch the status line shows the count
(`plan 2/5`).

## Folded tool output

`ui.collapse_tool_output`. Tool output is folded to one line (`▸ 42 lines of output`) instead of
its last six lines. **Ctrl+O** opens every folded output (up to its last 200 lines) and the
model's thinking; press it again to fold them. Failed calls are never folded.

## Syntax colours in diffs

`ui.syntax_highlight`. Diffs under tool calls, in approval prompts and in `/diff` colour
keywords, strings, comments, numbers and type names by the file's language (Rust, Python,
JavaScript and TypeScript, Go, C and C++, Java, shell, Ruby, TOML and YAML, JSON, SQL, Lua and
others). Added and removed lines keep their green and red on plain text.

## Status line

The status line under the input shows the mode, the model, the context meter and the turn's
tokens. Extra parts:

| Key | Shows |
|---|---|
| `status_git_branch` | the git branch (`⎇ main`), read from `.git` without running git |
| `status_quota` | what is left of your plan's daily tokens, after `manthan login` |
| `status_line_command` | a command of your own: its first line of output replaces the model, meter and tokens |

The chosen [output style](../output-styles/) is shown too (`style explanatory`). On a narrow
terminal the style, the quota and the branch are left out first.

A status line command runs in the project with `sh -c` (Windows: `cmd /C`) at most every
`status_line_refresh_ms` (1000) and after each turn, and must answer within 3 seconds. It
reads the state as JSON on standard input:

```json
{"session_id": "thr_…", "model": "local/qwen3-8b", "mode": "default",
 "cwd": "…", "project_root": "…", "git_branch": "main",
 "context_used_tokens": 2100, "context_limit_tokens": 8192,
 "quota_left_tokens": null, "output_style": null, "running": false}
```

Escape sequences and control characters in its output are removed. A failing command is
reported once and the built-in line stays. A `statusLine` object in a settings file
(`{"statusLine": {"command": "…", "refreshMs": 2000}}`) wins over `ui.status_line_command`; a
project's settings may set it only once the folder is trusted.

## Images and files in the input

`ui.paste_images`. Drag a file into the terminal (or paste its path):

- an image (`png`, `jpg`, `gif`, `webp`) becomes a chip such as `[image 1: shot.png]` and is sent
  to the model with the message;
- another file becomes an `@` mention (`@src/main.rs`), or a `[file: …]` chip when its path has
  spaces.

**Ctrl+V** pastes an image from the clipboard (macOS: built in; Linux: `wl-paste` or `xclip`).
Delete a chip from the input and its image is not sent. Images need
[`[media] enabled = true`](../media/) and a model that takes images.

## Vim keys

`ui.vim_mode`. The input starts in insert mode. **Esc** switches to normal mode (the input box
says `NORMAL`); while a turn runs, Esc on an empty input still interrupts it.

| Keys | In normal mode |
|---|---|
| `h` `l` `0` `^` `$` `w` `b` `e` | move |
| `j` `k` | move between lines; in a one-line input, the history (as Up and Down) |
| `i` `a` `I` `A` `o` `O` | back to insert mode |
| `x` `X` `D` `C` | delete a character, to the end of the line |
| `d` `c` `y` + motion, `dd` `cc` `yy` | delete, change, copy |
| `p` `P` | put what was deleted or copied |
| `u` | undo |

## Key bindings

`ui.keybindings`. `~/.manthan/keybindings.json` maps keys to actions:

```json
{
  "bindings": {
    "submit": "ctrl+s",
    "toggle_details": ["f2", "ctrl+y"]
  },
  "unbind": ["ctrl+u"]
}
```

A bound key does what the action's default key does; the default key keeps working. Actions:
`submit` (Enter), `newline` (Ctrl+J), `interrupt` (Esc), `quit` (Ctrl+D), `toggle_details`
(Ctrl+O), `toggle_todos` (Ctrl+T), `history_search` (Ctrl+R), `history_previous` (Up),
`history_next` (Down), `cycle_mode` (Shift+Tab), `clear_input` (Ctrl+U), `paste_image`
(Ctrl+V), `line_start` (Ctrl+A), `line_end` (Ctrl+E), `scroll_up` (PgUp), `scroll_down`
(PgDn). Keys are written like `ctrl+x`, `alt+enter`, `shift+tab`, `f2`, `esc` or a single
character. Unknown actions and keys are shown as warnings when the interface starts.

## Themes

`ui.theme`: `dark` (default), `light` for light terminal backgrounds, or `high-contrast`. With
`ui.color = false` or `NO_COLOR` set, only bold, italic and reverse are used.

## Notifications

`ui.notify_after_secs`. When a turn that took at least this many seconds ends, manthan rings
the terminal bell and asks the terminal for a desktop notification (iTerm2, kitty, WezTerm,
Ghostty, Windows Terminal and rxvt-style terminals show it; others ignore it). `0`, the
default, never notifies.

## Continue and resume

`manthan --continue` (`-c`) opens this project's most recent session; `manthan --resume`
(`-r`) lists the project's sessions to choose from, and `manthan --resume <session id>` opens
that one ([Sessions](../sessions/)).
