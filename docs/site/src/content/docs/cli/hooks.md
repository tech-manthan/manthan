---
title: Hooks
description: Run your own commands or HTTP endpoints when the manthan agent starts, gets a prompt, uses a tool, or stops.
sidebar:
  order: 9
---

:::note[Early release]
Hooks are off by default. Keys may still change before the first release.
:::

A hook is a shell command (or an HTTP endpoint) that runs at a fixed point of a session. It
gets a JSON description of what is happening and can add context for the model, block a
prompt or a tool call, change a tool's input, or make the agent go on instead of stopping.

Turn hooks on in `~/.manthan/config.toml`:

```toml
[hooks]
enabled = true
default_timeout_secs = 60      # a hook that runs longer is stopped (with everything it started)
max_output_bytes = 1048576     # more output than this is cut
http = true                    # false: HTTP hooks are skipped
```

## Where hooks are set

Under `"hooks"` in any [settings file](../settings/), and in plugins (`hooks/hooks.json`):

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [{ "type": "command", "command": "./scripts/check-command.sh", "timeout": 10 }]
      }
    ],
    "UserPromptSubmit": [
      { "hooks": [{ "type": "command", "command": "git branch --show-current" }] }
    ],
    "Stop": [
      { "hooks": [{ "type": "http", "url": "https://hooks.example.org/stop",
                    "headers": { "Authorization": "Bearer ${HOOK_TOKEN}" } }] }
    ]
  },
  "disableAllHooks": false
}
```

Hooks from every layer run; `disableAllHooks: true` turns all of them off (plugins' too). A
project's own settings files are only used when you trust the project, so an untrusted project's
hooks never run. An organization can allow only the hooks of the managed settings file
(`allowManagedHooksOnly`, or the server flag `agent.hooks.managed_only`).

`/hooks` lists every hook with its event, matcher, command and file, and says why a hook is
skipped (not trusted, managed hooks only, HTTP off, a matcher that is not a valid pattern).

## Events

| Event | When | `matcher` is matched against | What an answer can do |
|---|---|---|---|
| `SessionStart` | before the first message of a session, and again after `/clear` or a compaction | `startup`, `resume`, `clear`, `compact` | add context |
| `UserPromptSubmit` | you sent a message, before the model sees it | — | add context, or block it (the message is dropped and the reason shown) |
| `PreToolUse` | the model asked for a tool, before the permission check | tool name | deny it, ask you first, change its input |
| `PostToolUse` | the tool returned, before the model sees the result | tool name | add a note or feedback next to the result |
| `Notification` | an approval waits for you, or the session has waited 60 s for you | — | — |
| `Stop` | the model finished its answer | — | make it go on, with the reason as the next instruction |
| `SubagentStop` | a subagent is about to finish | — | as `Stop` |
| `PreCompact` | before `/compact` or an automatic compaction | `manual`, `auto` | — |
| `SessionEnd` | the session ends (`exit`) or is cleared (`clear`) | — | — |

Matchers: none, `""` or `*` match everything; anything else is a regular expression that must
match the whole name (`edit|write`, `mcp__tracker__.*`). Tool names are Manthan's (`bash`,
`edit`, `write`, `read`, …). A plain word written with a capital, such as `Bash` or `Edit`,
matches the tool whatever its case, so hooks written for other coding agents work.

## What a hook gets

The JSON on the command's standard input (or the body of the POST):

```json
{
  "session_id": "thr_…",
  "transcript_path": "~/.manthan/projects/…/sessions/thr_….jsonl",
  "cwd": "<project folder>",
  "permission_mode": "default",
  "hook_event_name": "PreToolUse",
  "tool_name": "bash",
  "tool_input": { "command": "npm test" },
  "tool_use_id": "call_1"
}
```

Each event adds its own fields: `source` (SessionStart), `prompt` (UserPromptSubmit),
`tool_name`, `tool_input`, `tool_use_id` and for PostToolUse `tool_response`, `message`
(Notification), `stop_hook_active` (Stop, SubagentStop: `true` when a Stop hook already made
this turn go on), `trigger` and `custom_instructions` (PreCompact), `reason` (SessionEnd).

## What a hook answers

A command hook answers with its exit code and output:

- **0**: success. Standard output that is a JSON object is read as the answer below; for
  `UserPromptSubmit` and `SessionStart`, plain text is added as context for the model.
- **2**: block. Standard error is the reason. For events that cannot block it is shown as a
  failure.
- **anything else**: the hook failed; this is shown and the session goes on.

An HTTP hook's answer is its body when the status is 2xx. Any other status, a redirect, a
timeout or a connection error is a failure that never blocks.

```json
{
  "continue": true,
  "stopReason": "shown when continue is false",
  "systemMessage": "shown to you",
  "decision": "block",
  "reason": "why",
  "hookSpecificOutput": {
    "hookEventName": "PreToolUse",
    "permissionDecision": "deny",
    "permissionDecisionReason": "use the npm script instead",
    "updatedInput": { "command": "npm run test" },
    "additionalContext": "more for the model"
  }
}
```

When several hooks match they run at the same time. Any block blocks; `deny` beats `ask` beats
`allow`; context from all of them is joined in the order of the settings; the last
`updatedInput` wins; `continue: false` from any hook ends the turn.

### Hooks and permissions

`PreToolUse` runs before the [permission rules](../permissions/). A hook's `deny` refuses the
call, and its `ask` makes the agent ask you even where a rule would allow. A hook's `allow`
never skips a question that the rules or the mode would ask, and never passes a deny rule.
An `updatedInput` is checked by the rules again before it runs.

## How commands run

Hook commands run with `sh -c` (`cmd /C` on Windows) in the project root, with
`MANTHAN_PROJECT_DIR` set to it, `MANTHAN_PLUGIN_ROOT` set to a plugin's folder for a plugin's
hooks, and the settings' `env`. The provider API keys and the variables in
`tools.bash_env_remove` are removed. At the timeout the hook and every process it started are
stopped.

HTTP hooks use `https` (plain `http` only to `localhost`), never follow redirects, refuse private
network addresses, and fill `${VAR}` in headers from your environment (a missing variable is an
error, so no header is sent half-filled).

Every hook run shows as one line in the conversation with its result and how long it took.
