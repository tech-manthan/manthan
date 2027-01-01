---
title: Settings files
description: The manthan CLI's config.toml, the three settings.json layers and its environment variables.
sidebar:
  order: 8
---

:::note[Early release]
Keys may still change before the first release.
:::

The CLI has two kinds of files, both under `~/.manthan` (or `MANTHAN_CLI_HOME`).

## config.toml: provider, model and behaviour

`~/.manthan/config.toml`. Later wins: built-in defaults → this file → `MANTHAN_CLI_*`
environment variables → command-line options. Unknown keys are errors.

```toml
model = { provider = "manthan", model = "<model name>" }    # no default

[server]
url = "https://your-server.example"
flags_refresh_secs = 300

[providers.manthan]
kind = "manthan-server"
base_url = "https://your-server.example/v1"
max_retries = 4                # retries of a failed model call; 0: none (see below)

[agent]
retry_backoff_ms = 1000        # first wait before retrying a broken stream; doubles

[context]                      # see Context and compaction
compact_percent = 85           # summarise older turns above this share of the context
micro_compact_percent = 60
reserve_output_tokens = 4096
max_import_depth = 5
keep_recent_turns = 2          # recent turns never compacted
summary_max_tokens = 2048
micro_compact_inputs = false   # also shorten long text in old file-writing tool calls
reasoning_last_step_only = false  # send only the latest step's reasoning back to the model

[context.models."local/small-model"]   # per model: any of the five thresholds above
compact_percent = 70

[checkpoints]                  # see Checkpoints and rewind
enabled = false                # a checkpoint after every turn; /rewind
keep = 100                     # checkpoints kept per session
max_file_bytes = 10485760      # larger files are not saved (cannot be rewound)

[memory]                       # see Memory
auto_memory = false            # the memory tool and the MEMORY.md index
index_max_bytes = 25600
org_memory = false             # your organisation's memory from the server
semantic_recall = false        # attach related notes to each message
embedding_model = "manthan/<embedding model>"   # no default; needed for recall
recall_dirs = []               # Markdown folders searched besides the memory entries
recall_top_k = 3
recall_min_similarity = 30     # percent
recall_max_files = 200

[tools]
bash_timeout_secs = 120
bash_max_timeout_secs = 600
max_output_bytes = 30000       # longer tool output is saved to a file, the model sees head and tail
web_fetch_max_bytes = 5242880
# More tools, each off until switched on (see More tools):
notebook_edit = false          # notebook_edit: change one cell of a .ipynb notebook
ask_user = false               # ask_user: the model may ask you a question and wait for the answer
web_search = false             # web_search: needs web_search_url
web_search_provider = "searxng"  # "searxng" (a self-hosted SearXNG) or "server" (the Manthan Server's search)
web_search_url = ""            # SearXNG base URL (its JSON format must be on)
web_search_max_results = 5     # results per search, 1 to 20
web_search_safe = 1            # SafeSearch: 0 off, 1 moderate, 2 strict
web_search_timeout_secs = 10
lsp = false                    # lsp and lsp_rename: ask language servers about code
lsp_timeout_secs = 30          # per request, and for a server's start
browser = false                # browser: drive a running Chrome over the DevTools Protocol
browser_cdp_url = ""           # e.g. http://127.0.0.1:9222 (Chrome started with --remote-debugging-port)
browser_timeout_secs = 30
browser_max_text_chars = 20000 # page text returned by read_text

[tools.lsp_servers.rust]       # one table per language; the file extension picks the server
command = ["rust-analyzer"]
extensions = ["rs"]

[sandbox]                      # the OS sandbox for commands, see Sandbox
enabled = false                # use it at all; settings files cannot turn it on while this is false
fail_closed = true             # sandbox unavailable: ask before running unconfined (false: run, with a warning)
linux_mechanism = "auto"       # "auto", "bubblewrap" or "landlock"
egress_proxy = true            # the local proxy for allowed hosts (false: no network in the sandbox)
proxy_max_body_bytes = 67108864  # largest plain-HTTP body the proxy relays

[media]                        # pictures, PDFs, Office files, audio and video, see Media
enabled = false                # convert media files for read, web_fetch, @ mentions and pasted images
max_image_side = 1568          # longest side of an image sent to the model, in pixels
max_images = 20                # images sent at most (the newest; older ones become a note)
max_file_bytes = 104857600     # larger files are refused
pdf_default_pages = 20         # pages of a PDF read when `pages` is not given (also slides, cells)
table_default_rows = 200       # rows of a sheet or CSV read when `pages` is not given
# pdfium_library = "/path/to/libpdfium.dylib"  # default: ~/.manthan/lib/pdfium/, then the system
# ffmpeg = "/path/to/ffmpeg"                   # default: ffmpeg on PATH
# whisper = "/path/to/whisper-cli"             # default: whisper-cli on PATH
# whisper_model = "/path/to/ggml-base.en.bin"  # needed for whisper-cli
video_frame_interval_secs = 2.0  # one video frame every this many seconds
video_max_frames = 24          # frames of one video at most
vision_fallback = false        # describe images with vision_model for a model without vision
# vision_model = "<provider>/<model>"         # default: the server flag agent.media.vision_model
# transcription_model = "<provider>/<model>"  # transcribe on the server instead of whisper-cli
program_timeout_secs = 300     # ffmpeg, ffprobe and whisper-cli are stopped after this

[ui]
show_reasoning = false         # true: keep the model's thinking open after it finishes (Ctrl+O toggles)
color = true                   # NO_COLOR also turns colour off
suggestions = true             # the / menu and its argument lists
file_suggestions = true        # @ suggests files
file_index_limit = 20000       # most files indexed for @
mode_cycle = true              # Shift+Tab cycles default, accept-edits, plan (and auto when allowed)
save_history = true            # input history per project, never lines that look like secrets
history_size = 1000
multiline = true               # Shift+Enter and \ Enter add a line
paste_collapse_lines = 10      # show a paste this long as [pasted N lines]; 0: never
approval_key_delay_ms = 500    # keys typed sooner after an approval prompt opens do not answer it
shell_mode = true              # !command runs through the bash tool and the permission rules
init_command = true            # /init
context_command = true         # /context
status_command = true          # /status
cost_command = true            # /cost, /usage
doctor_command = true          # /doctor
config_command = true          # /config, /settings
export_command = true          # /export
copy_command = true            # /copy
diff_command = true            # /diff
review_command = true          # /review
memory_command = true          # /memory
rename_command = true          # /rename
rewind_command = true          # /rewind
login_command = true           # /login, /logout
mcp_command = true             # /mcp, /mcp login <server>
sandbox_command = true         # /sandbox
double_esc_rewind = false      # Esc twice on an empty input opens the rewind list
memory_shortcut = false        # "# note" adds the note to AGENTS.md instead of sending it
todo_panel = false             # the plan list above the input (Ctrl+T hides it)
collapse_tool_output = false   # fold tool output to a line count (Ctrl+O opens it)
syntax_highlight = false       # colour the code in diffs by its language
status_git_branch = false      # the git branch in the status line
status_quota = false           # what is left of the plan's daily tokens (needs `manthan login`)
status_line_command = ""       # a command whose first output line replaces the status line
status_line_refresh_ms = 1000  # run it at most this often (and after each turn)
paste_images = false           # drag in files and Ctrl+V images (images need [media] enabled)
vim_mode = false               # vim keys in the input
keybindings = false            # read ~/.manthan/keybindings.json
theme = "dark"                 # dark, light or high-contrast
notify_after_secs = 0          # bell and desktop notification after a turn this long; 0: never

[app_server]
enabled = false                # allow `manthan app-server` (see App-server and SDKs)
websocket = false              # allow --listen ws://127.0.0.1:<port>
local_socket = true            # allow --listen unix:<path> and pipe:<name>
max_threads_per_connection = 16
max_queued_events = 10000      # messages waiting for a slow client before it is cut off

[permissions]
audit = true                   # append every permission decision to projects/<project>/audit.jsonl
auto_mode = false              # auto mode may be chosen (it also needs the OS sandbox)

[hooks]
enabled = false                # run hooks from the settings files and plugins
default_timeout_secs = 60      # a hook without its own timeout is stopped after this
max_output_bytes = 1048576     # hook output beyond this is cut (an HTTP answer beyond it fails)
http = true                    # false: HTTP hooks are skipped

[skills]
enabled = false                # list skills to the model and offer the skill tool
max_listed = 50                # most skills in the list
max_description_chars = 1024   # each description is cut to this

[commands]
enabled = false                # custom slash commands from .manthan/commands and plugins
shell_expansion = true         # run !`cmd` lines of a command (through the permission rules)

[plugins]
enabled = false                # load enabled plugins; allow `manthan plugin` to install them
require_signature = true       # only plugins signed by a trusted key
trusted_keys = []              # base64 Ed25519 public keys

[mcp]
enabled = false                # connect the MCP servers from mcp.json files and plugins
startup_timeout_secs = 30      # a server that has not answered initialize by then is failed
tool_timeout_secs = 600        # one MCP tool call is stopped after this
deferred_tools_threshold = 40  # more MCP tools than this: list them by name, load with tool_search
max_output_bytes = 30000       # an MCP tool result beyond this is cut (the rest is saved to a file)
sampling = false               # servers may ask the session's model for a completion (asked each time)
elicitation = true             # servers may ask you a question during a tool call
prompts_as_commands = true     # server prompts become /mcp__server__prompt commands

[subagents]
enabled = false                # offer the task tool and agents from .manthan/agents
max_parallel = 4               # most subagents running at once (an org flag can lower it)
max_depth = 1                  # nesting; 1 = subagents cannot start subagents
max_steps = 100                # most model calls of one subagent run
worktrees = true               # allow isolation: "worktree" (git worktree per run)
background_tasks = false       # background subagents, send_message, monitor, bash run_in_background
max_background_tasks = 8       # most background tasks running at once per session
scheduled_tasks = false        # the schedule tool: prompts sent later while the session is open
```

[Hooks](../hooks/), [skills](../skills/), [custom commands](../custom-commands/),
[plugins](../plugins/), [subagents and background tasks](../subagents/) and
[MCP servers](../mcp/) each have their own page.

What each `[ui]` key does is on [Keyboard and shortcuts](../keyboard/#settings) and
[Slash commands](../commands/#switching-commands-off). In the interface, `/config` shows every
setting and where its value comes from, and `/config set ui.<key> <value>` changes a `[ui]` key.

For one run, `--set <key>=<value>` (repeatable) sets any key and wins over the file and the
environment: `manthan --set ui.shell_mode=false`.

### Retries

`max_retries` of a provider is the one count of retries of a failed model call, `0` for none at
all. The provider retries a request that failed before its answer started (a 408, 429 or 5xx
answer, or a connection that failed), with a growing wait (`retry_initial_backoff_ms`,
`retry_max_backoff_ms`, or the server's `Retry-After` up to `retry_max_wait_secs`). The agent
retries an answer whose stream broke off before any of it was shown, waiting `retry_backoff_ms`,
then twice that, and so on; each such retry shows a warning (`retrying in … ms (attempt 1 of
4)`). A call that failed before its stream started is not retried again by the agent. An answer
the client cannot read (a stream event that is not valid JSON) is not retried: the error quotes
what the server sent. `agent.stream_retries`, if set, replaces `max_retries` for broken streams
only.

## settings.json: permissions per user and project

Settings come from these layers, highest first:

| Layer | Where | Who writes it |
|---|---|---|
| managed settings | `/Library/Application Support/Manthan/managed-settings.json` (macOS), `/etc/manthan/managed-settings.json` (Linux), `%ProgramData%\Manthan\managed-settings.json` (Windows) | the machine's administrator |
| server policy | the server's `agent.*` flags and `GET /v1/agent/policy`, cached in `~/.manthan/flags.json` and `policy.json` | your organisation |
| command line | `--settings <file or JSON>`, `--allow`, `--ask`, `--deny`, `--mode` | you, this run |
| `<project>/.manthan/settings.local.json` | you, this project | not committed (keep it git-ignored) |
| `<project>/.manthan/settings.json` | the project, shared | committed |
| `~/.manthan/settings.json` | you, every project | — |
| plugins | enabled plugins' hooks | plugin authors |

Single values: the highest layer that sets one wins (`--mode` always wins for the starting
mode). Rule lists, hooks and domain lists: merged from all layers, each entry keeping its source.
Unknown keys are errors, in every layer.

- **Trust.** In a folder you have not trusted, its two `.manthan` files may only tighten: deny
  and ask rules, `defaultMode` `plan` or `default`, turning the sandbox on, denied domains and
  refused MCP servers. Everything else they set is ignored, and `/permissions` lists it.
- **Policy-only keys.** `allowManagedPermissionRulesOnly`, `allowManagedHooksOnly`,
  `allowedMcpServers` and `deniedMcpServers` count only in managed settings and the server policy;
  `disableBypassMode` also in your user file. With `allowManagedPermissionRulesOnly` only managed
  and server rules apply; with `allowManagedHooksOnly` only their hooks run.
- **Plugins** may only add hooks.
- `--settings` takes a path (relative to the current folder) or a JSON object:
  `manthan --settings '{"permissions": {"deny": ["WebFetch"]}}'`.
  `MANTHAN_CLI_MANAGED_SETTINGS=<path>` reads the managed file from another place.

```json
{
  "permissions": {
    "allow": ["Bash(npm test:*)", "Edit(src/**)"],
    "ask": ["Bash(git push:*)"],
    "deny": ["Read(./.env)"],
    "defaultMode": "default",
    "additionalDirectories": ["../shared-lib"]
  },
  "model": "manthan/<model name>",
  "env": { "CARGO_TERM_COLOR": "never" }
}
```

The `sandbox` section (`enabled`, `autoAllowBashIfSandboxed`, `allowUnsandboxedCommands`,
`excludedCommands`, `writableRoots`, `network.allowedDomains`, `network.deniedDomains`,
`network.allowLocalBinding`) is described on [Sandbox](../sandbox/#turning-it-on).

`defaultMode` is one of `plan`, `default`, `accept-edits`, `auto`, `bypass` ([Modes](../modes/)).

| Key | Effect |
|---|---|
| `[permissions] audit` | `true` (default): every permission decision goes to the [audit log](../permissions/#audit-log) |
| `[permissions] auto_mode` | `false` (default): [auto mode](../modes/#auto-mode) cannot be chosen |
| `sandbox.autoAllowBashIfSandboxed` | shell commands run without asking in `default` and `accept-edits` while the sandbox is available |
| `sandbox.excludedCommands` | command patterns (`docker:*`) that run outside the sandbox and so always ask in auto mode |

Rule syntax: [Permissions and rules](../permissions/).

Keys for hooks, plugins and output styles:

| Key | What it is |
|---|---|
| `hooks` | [hooks](../hooks/) by event; hooks from every layer run |
| `disableAllHooks` | `true`: no hook runs, plugins' included |
| `allowManagedHooksOnly` | in the managed file: only its own hooks run |
| `enabledPlugins` | `{"<plugin>@<marketplace>": true}`; `manthan plugin enable` writes it in `~/.manthan/settings.json` |
| `extraKnownMarketplaces` | marketplaces by name, `{"acme": {"source": "git", "url": "…"}}` (also `"url"` and `"directory"` with `"path"`) |
| `outputStyle` | the [output style](../output-styles/) by name |
| `checkpoints` | `true`/`false`: wins over `[checkpoints] enabled` ([Checkpoints](../checkpoints/)) |
| `autoMemory` | `true`/`false`: wins over `[memory] auto_memory` ([Memory](../memory/)) |

A managed settings file (`/Library/Application Support/Manthan/managed-settings.json` on macOS,
`/etc/manthan/managed-settings.json` on Linux, or the path in `MANTHAN_CLI_MANAGED_SETTINGS`) is
read first and is meant for an administrator.

## Environment variables

| Variable | Effect |
|---|---|
| `MANTHAN_CLI_HOME` | the CLI's folder (default `~/.manthan`) |
| `MANTHAN_CLI_ALLOW_BYPASS=1` | permits `bypass` mode |
| `MANTHAN_CLI_MANAGED_SETTINGS` | the managed settings file to read instead of the one for this OS |
| `MANTHAN_CLI_*` | any `config.toml` key, `__` between levels: `MANTHAN_CLI_MODEL`, `MANTHAN_CLI_UI__SUGGESTIONS=false` |
| the names in `api_key_env` | provider API keys |
| `NO_COLOR` | no colour |
