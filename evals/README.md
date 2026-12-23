# evals

The agent's task suite and runner (workstream 2.G, `docs/phases/PHASE-2-agent-cli-mvp.md`).

Planned layout:

- `tasks/<name>/`: one small, self-contained sample repo per task (fix a failing test, rename a
  function across files, add a CLI flag, find and explain a bug), a `task.toml` with the prompt,
  and an automatic checker.
- A runner behind `just eval --model <provider>/<model>` that runs `manthan exec` on each task
  and reports pass rate, tokens, time and tool-call errors as JSON and a markdown table.
- `baselines/<date>-<model>.md`: recorded baseline runs.

The model under test always comes from the command line or config; nothing here names one.
Phase 2.0 creates only this placeholder.
