# evals

The agent's task suite and runner.

Each task is a small sample repo with a prompt (or a session of several prompts) and an
automatic checker. The runner copies the repo to a fresh temporary directory, lets the agent
work on it against the model under test, then runs the checker on the result. It reports pass
rate, tokens, time and tool-call errors as JSON and as a markdown table.

The runner builds the agent exactly as `manthan exec` does (`manthan_cli::runtime`), with the
real built-in tools, MCP servers, hooks, skills, media input and checkpoints, the real
permission engine and real stores in a throwaway Manthan home. The model, endpoint and API-key
variable always come from flags or the environment; nothing here names a provider URL.

## Layout

```text
evals/
  run.sh             runs the runner from the repo root (`just eval` calls it)
  check.sh           checks the suite without a model: runner fmt, clippy and tests,
                     shell and Python syntax, and `check-tasks` over every task
  runner/            the `manthan-eval` binary (crate `manthan-evals`)
  tasks/
    lib.sh           helpers for checkers (`unchanged`, `answer_has`, `cargo_test`, ...)
    _fixtures/       shared helpers: fake_mcp.py (a local MCP server), make_media.py
                     (writes the Word, Excel, PowerPoint, PDF and notebook samples)
    <task>/
      task.toml      prompt, category, language; optional timeout_secs, max_steps,
                     context_window, [[turns]] and [config]
      repo/          the sample repo (each run works on a fresh copy)
      home/          optional: files for the throwaway Manthan home (settings.json, mcp.json,
                     skills/<name>/SKILL.md, ...)
      check.sh       exit 0 = solved
      solution/      known-good: files/ laid over the repo, delete.txt (paths to remove),
                     answer.md as the final answer, run.json as what the agent did
      bad/<variant>/ known-bad solutions in the same layout; the checker must reject each
      mutants/       (write-test tasks) broken implementations the agent's tests must catch
  results/           run output, git-ignored: results/<run id>/
  baselines/         recorded runs: <date>-<model>[-<label>].md
```

## Running the baseline

Needs a running OpenAI-compatible endpoint (Manthan Server or llama-server) with the model
loaded; the tasks themselves need `cargo`, `python3`, `node`, `bash` and `git`, and no network.

Against Manthan Server, with an API key in an environment variable (only its **name** goes on the
command line):

```sh
export MANTHAN_API_KEY=...            # a Manthan Server API key
just eval --model qwen3-4b \
  --provider-kind manthan-server \
  --base-url "$MANTHAN_URL/v1" \
  --api-key-env MANTHAN_API_KEY \
  --baseline
```

`$MANTHAN_URL` stands for the server's `public_url` (or its local listen address). Manthan Server
reports the model's context window through `/v1/models`. For a bare OpenAI-compatible endpoint
(llama-server, vLLM, Ollama) use the default `--provider-kind openai-compatible` and give the
window yourself, e.g. `--context-window 32768`; leave out `--api-key-env` when it has no auth.

Run it with `just eval` (or `evals/run.sh`, which takes the same
arguments): `just eval --model qwen3-4b --provider-kind manthan-server --base-url ... --api-key-env ... --baseline`.

The same settings can come from the environment: `MANTHAN_EVAL_MODEL`, `MANTHAN_EVAL_BASE_URL`,
`MANTHAN_EVAL_PROVIDER_KIND`, `MANTHAN_EVAL_API_KEY_ENV`, `MANTHAN_EVAL_CONTEXT_WINDOW`.

Other options (`evals/run.sh run --help`):

| Option | Default | Meaning |
|---|---|---|
| `--task SUBSTRING` | all | only tasks whose name contains it (repeatable) |
| `--timeout-secs N` | 600 | agent wall-clock limit per task (a task's `timeout_secs` wins) |
| `--max-steps N` | 40 | most model calls per task (a task's `max_steps` wins) |
| `--check-timeout-secs N` | 300 | checker limit |
| `--max-output-tokens N` | model's | output cap per model call |
| `--results DIR` | `evals/results` | where `<run id>/` goes |
| `--baseline` | off | also write `evals/baselines/<date>-<model>[-<label>].md` |
| `--label TEXT` | none | names the run (`v1-prompts`, `tuned`): in the report, the run id and the baseline's name |
| `--baselines-dir DIR` | `evals/baselines` | where baselines go |
| `--keep` | off | keep each task's repo copy and print its path |
| `--slow` | off | also run tasks marked `slow = true` (the two-hour session) |
| `--agent-config FILE` | none | a TOML file of agent settings (`[context]`, `[agent]`, ...) laid over the defaults for every task, under each task's own `[config]` |

### Where results go

- `evals/results/<UTC time>-<model>/results.json`: everything, per task: pass/fail, agent status,
  final answer, tokens (in, out, cached), model calls, tool calls per tool, tool-call errors,
  denied approvals, warnings, wall time, and the end of the checker's output.
- `evals/results/<run id>/results.md`: the summary and one table row per task.
- `evals/results/<run id>/<task>.events.jsonl`: every agent event, for prompt tuning.
- With `--baseline`: a copy of the markdown table as
  `evals/baselines/<YYYY-MM-DD>-<model>[-<label>].md`. Commit that file. Neither file records
  the endpoint URL.
- Each report names the prompt version (`manthan_agent_core::prompts::VERSION`), the suite's
  git commit (with `-dirty` for uncommitted changes), the context window given on the command
  line, and the pass rate per category.
- `manthan-eval report <results.json>... [--tasks-from DIR] [--out DIR] [--label TEXT]
  [--baseline]` rewrites the table (and the baseline) from a run's JSON, e.g. one written by an
  older runner. Several runs of one model and prompt version (a suite run in parts) are merged,
  a later run's result replacing an earlier one's; `--tasks-from` keeps only the tasks of
  another suite directory (to compare on an older, smaller suite).

## How a task runs

1. The sample repo is copied to `$TMPDIR/manthan-eval-<task>-...` (build output skipped), and
   the task's `home/` (if any) to a fresh Manthan home, with placeholders filled in (below).
2. The agent is built as `manthan exec` builds it, with the task's `[config]` laid over the
   defaults. A thread starts in `accept-edits` mode with these rules: `Bash` allowed,
   `WebFetch` denied, plus any rules in the home's `settings.json`. Anything else that would ask
   (a path outside the project, say) is answered "deny", as a non-interactive `manthan exec`
   would; denials are counted. The project's own `.manthan/` settings are not trusted, the
   user's `~/.manthan` is not read, and the built-in sensitive-path denies apply. The API-key
   variable, `CARGO_TARGET_DIR` and `CARGO_BUILD_TARGET_DIR` are removed from the environment of
   the agent's commands.
3. The prompt from `task.toml` is sent as the first turn, then each `[[turns]]` entry in order:
   another prompt, or a rewind to the checkpoint of an earlier message turn. A turn ends when the
   agent stops or at the step limit; the whole session has the time limit (then it is
   interrupted and marked `timeout`).
4. `check.sh` runs in the copy. The copy is deleted (unless `--keep`).

### task.toml

```toml
prompt = "Add `perimeter(w, h)` to shapes.py."   # the first message turn
category = "rewind"                              # see the categories below
language = "python"
timeout_secs = 900        # optional, for the whole session
max_steps = 40            # optional, model calls per message turn
context_window = 4096     # optional: a smaller window than the run's (forces compaction)
slow = false              # optional: true for sessions that take hours; `run` skips them
                          # unless `--slow` is given

[[turns]]                 # optional: more message turns ...
prompt = "Now make `area` round its result."

[[turns]]                 # ... or a rewind to the checkpoint of message turn 1
rewind = { turn = 1, scope = "both", before = false }   # scope: both, files, conversation

[config.checkpoints]      # optional: agent settings, same keys as config.toml
enabled = true
```

String values in `[config]` and every text file in `home/` may use placeholders:
`{{task_dir}}` (this task's directory), `{{tasks_dir}}` (the suite), `{{work}}` (the repo
copy), `{{home}}` (the throwaway Manthan home) and `{{env:NAME}}` (an environment variable; the
run fails if it is unset). For example an MCP server in `home/mcp.json`:
`{"mcpServers": {"inventory": {"command": "python3", "args": ["{{tasks_dir}}/_fixtures/fake_mcp.py", "{{task_dir}}/server.json"]}}}`.

### What a checker gets

| Variable | Meaning |
|---|---|
| `EVAL_LIB` | `tasks/lib.sh`, to `source` |
| `EVAL_ORIGINAL` | the pristine repo, for `unchanged` |
| `EVAL_TASK_DIR` | the task's directory (`mutants/`, `verify.py`, ...) |
| `EVAL_ANSWER` | a file with the agent's final reply |
| `EVAL_RUN` | a JSON file with what the agent did: `status`, `answers` (the reply of each message turn), `turns`, `tool_calls`, `tool_errors`, `tools_used` (calls per tool), `compactions`, `checkpoints`, `rewinds`, `hooks` (runs per hook event), `approvals_denied`, `usage` |

Helpers in `lib.sh`: `fail`, `unchanged PATH...`, `answer_has REGEX WHAT`, `run_or_fail WHAT
CMD...`, `cargo_test`, `py_test`, `node_test`, `no_word WORD PATH...`, `count REGEX FILE`,
`expect_output WANT CMD...`, `run_field NAME`, `used_tool REGEX`, `compacted [N]`,
`turns_done N`, `turn_answer_has N REGEX [WHAT]`, `hook_ran EVENT`.

## Tasks

102 tasks in 17 categories (`evals/run.sh list` prints them all):

| Category | Tasks | What they test |
|---|---:|---|
| fix-test, fix-build | 12 | find and fix a bug so the tests or the build pass, tests untouched |
| implement | 6 | fill in a function to satisfy tests or a doc comment |
| add-flag, config | 7 | add a command-line flag; write a config file or npm scripts |
| explain, inspect | 8 | answer a question about the code without changing it |
| rename, refactor | 17 | multi-file changes: rename across modules, extract or move modules, add a parameter or an enum variant, callbacks to async, a dataclass |
| write-test | 3 | write tests that catch broken implementations (`mutants/`) |
| search | 12 | tool-heavy work over many files: callers, imports, unused code, env vars, broken links, a version bump |
| long-session | 7 | sessions of 4 to 12 message turns over long files in a small window, so the context is compacted; facts and rules from early turns must survive. `long-session-two-hours` (12 turns, at least three compactions, up to two hours) is marked `slow` |
| mcp | 8 | tools and resources of one or two local fake MCP servers (`_fixtures/fake_mcp.py`), including a tool error |
| hooks | 5 | PreToolUse, PostToolUse, UserPromptSubmit and Stop hooks that block, add context or give feedback |
| skills | 5 | choosing and following skills, including one that bundles a script |
| media | 8 | Word, Excel, PowerPoint, CSV, notebook, PDF and audio files read through media input |
| rewind | 4 | rewinding files, the conversation or both, and to before the first turn |

The media samples are our own text, written by `_fixtures/make_media.py` (the audio memo with
macOS `say` and `ffmpeg`). The PDF and audio tasks need pdfium and a Whisper model, named by
`MANTHAN_TEST_PDFIUM_LIBRARY` and `MANTHAN_TEST_WHISPER_MODEL`.

Checkers are deterministic: they run the repo's tests or the program on fixed inputs, compare
files with the pristine repo (`unchanged`), and match explanations against keyword patterns
(`answer_has`). Tests the agent must not touch are compared byte for byte, so editing a test to
pass fails the task.

## Adding a task

1. Create `tasks/<name>/` with `task.toml`, `repo/`, `check.sh` (start it with
   `source "$EVAL_LIB"`), `solution/` and at least one `bad/<variant>/`. Rust sample crates need
   an empty `[workspace]` table and no dependencies; Python tests use `unittest`; JavaScript
   tests use `node:test`.
2. `evals/run.sh check-tasks --task <name> --verbose` must say `ok` for every case: the
   untouched repo and every bad variant rejected, the solution accepted.
3. Keep it small enough for a ~4B local model: one or two files to read, one clear goal.
4. Things the agent did (a compaction, a tool, a hook) are checked through `EVAL_RUN`; give
   `solution/` and `bad/` a `run.json` with the fields the checker reads.

## Prompt versions

The system prompt, compaction prompt and tool descriptions live in
`crates/manthan-agent-core/prompts/v<N>/`; each report names the version it ran with. Results
per version and model are in `baselines/` (see `baselines/README.md` for the comparison).

## Checking the runner

The runner is a workspace crate (`manthan-evals`), so `just check` covers it: formatting, clippy
(warnings as errors), the tests and cargo-deny. `evals/check.sh` runs the runner's checks and
the whole task suite's self-check without the rest of the workspace. The tests include
`tests/checkers.rs` (every checker against its reference solutions; at least 100 tasks and
every category) and `tests/mock_run.rs`: the `manthan-eval` binary against a scripted
OpenAI-compatible server on 127.0.0.1, which solves and fails tasks on purpose and drives MCP,
hook, skill, rewind and media tasks through the real runtime, checking pass rate, token and
tool-call counts, the API key read from the named variable, and the JSON, markdown and baseline
files.
