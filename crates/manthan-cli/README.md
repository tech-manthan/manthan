# manthan-cli

The `manthan` binary, a thin client over `manthan-agent-core`:

- `manthan`: the interactive TUI (ratatui + crossterm): streaming markdown, tool calls with
  diffs, an approval prompt showing the command, diff or URL (y once, s session, a always in
  this project, n deny, d deny with a note, e edit then allow), Shift+Tab mode switch, token
  meter, Esc to interrupt, `/help`, `/clear`, `/compact`, `/mode`, `/model`, `/permissions`,
  `/resume`, `/quit`.
- `manthan exec "<task>" [--output text|json|stream-json]` for scripts and CI: approvals come
  from rules and flags only (`--allow`, `--deny`, settings files).
- `manthan login [<server-url>]` (device flow), `logout`, `status`; `resume`, `sessions
  list|search`, `config init|path`.

Files live in `~/.manthan` (or `MANTHAN_CLI_HOME`): `config.toml`, `credentials.json`
(owner-only), `flags.json`, `trusted-projects.json`, sessions. Nothing has a built-in URL or
model: `manthan login` writes the server and model, `manthan config init` adds other providers.

Startup draws the first frame before the agent is built; `manthan --exit-after-first-frame`
prints the time to it.

Owner: workstream 2.F. Contract: `docs/specs/agent-interfaces.md` § CLI.
