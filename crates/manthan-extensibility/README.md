# manthan-extensibility

What users and plugins add to the agent (ARCHITECTURE-PLAN §7.1):

- **Hooks** (`hooks`): commands or HTTP endpoints run at the nine events of
  [`HookEventName`]; they can block, change a tool's input, decide a permission or add context.
  Payloads and answers are JSON (`docs/specs/agent-extensions.md` § Hooks).
- **Skills** (`skills`): folders with a `SKILL.md`; only name and description sit in the prompt
  until the model uses one (progressive disclosure).
- **Slash commands** (`commands`): `.manthan/commands/*.md` (project) and
  `~/.manthan/commands/*.md` (user), with `$ARGUMENTS` and `$1`…`$9`.
- **Custom agents** (`agents`): `.manthan/agents/*.md`, used by the subagent tool.
- **Plugins** (`plugins`): a manifest bundling skills, commands, agents, hooks, MCP servers and
  output styles; marketplaces (git, URL or directory); signatures checked with Ed25519.

Front matter is YAML (`yaml_serde`, ADR-0026). Contract: `docs/specs/agent-extensions.md`.
