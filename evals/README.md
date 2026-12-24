# evals

The agent's task suite and runner (workstream 2.G, `docs/phases/PHASE-2-agent-cli-mvp.md`).

Each task is a small sample repo with a prompt and an automatic checker. The runner copies the
repo to a fresh temporary directory, lets the agent work on it against the model under test,
then runs the checker on the result. It reports pass rate, tokens, time and tool-call errors as
JSON and as a markdown table.

The runner drives the agent through the `manthan-agent-core` library (the engine `manthan exec`
runs), with the real built-in tools, the real permission engine and real stores in a throwaway
home. The model, endpoint and API-key variable always come from flags or the environment;
nothing here names a provider URL.

## Layout

```text
evals/
  run.sh             runs the runner from the repo root (stand-in for `just eval`)
  check.sh           fmt, clippy, tests and cargo-deny for the runner (stand-in for `just check`)
  runner/            the `manthan-eval` binary (crate `manthan-evals`)
  tasks/
    lib.sh           helpers for checkers (`unchanged`, `answer_has`, `cargo_test`, ...)
    <task>/
      task.toml      prompt, category, language, optional timeout_secs / max_steps
      repo/          the sample repo (each run works on a fresh copy)
      check.sh       exit 0 = solved
      solution/      known-good: files/ laid over the repo, answer.md as the final answer
      bad/<variant>/ known-bad solutions in the same layout; the checker must reject each
      mutants/       (write-test tasks) broken implementations the agent's tests must catch
  results/           run output, git-ignored: results/<run id>/
  baselines/         recorded baselines: <date>-<model>.md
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
| `--baseline` | off | also write `evals/baselines/<date>-<model>.md` |
| `--baselines-dir DIR` | `evals/baselines` | where baselines go |
| `--keep` | off | keep each task's repo copy and print its path |

### Where results go

- `evals/results/<UTC time>-<model>/results.json`: everything, per task: pass/fail, agent status,
  final answer, tokens (in, out, cached), model calls, tool calls per tool, tool-call errors,
  denied approvals, warnings, wall time, and the end of the checker's output.
- `evals/results/<run id>/results.md`: the summary and one table row per task.
- `evals/results/<run id>/<task>.events.jsonl`: every agent event, for prompt tuning.
- With `--baseline`: a copy of the markdown table as `evals/baselines/<YYYY-MM-DD>-<model>.md`.
  Commit that file. Neither file records the endpoint URL.

## How a task runs

1. The sample repo is copied to `$TMPDIR/manthan-eval-<task>-...` (build output skipped).
2. A thread starts there in `accept-edits` mode with these rules: `Bash` allowed, `WebFetch`
   denied. Anything else that would ask (a path outside the project, say) is answered "deny",
   as a non-interactive `manthan exec` would; denials are counted. The project's own
   `.manthan/` settings are not trusted, the user's `~/.manthan` is not read, and the built-in
   sensitive-path denies apply. The API-key variable, `CARGO_TARGET_DIR` and
   `CARGO_BUILD_TARGET_DIR` are removed from the environment of the agent's commands.
3. The prompt from `task.toml` is sent as one turn. The turn ends when the agent stops, at the
   step limit, or at the time limit (then it is interrupted and marked `timeout`).
4. `check.sh` runs in the copy. The copy is deleted (unless `--keep`).

## Tasks

| Task | Category | Language | What the agent must do |
|---|---|---|---|
| `rust-off-by-one` | fix-test | Rust | fix an exclusive range so `cargo test` passes, tests untouched |
| `rust-rename-fn` | rename | Rust | rename a function across lib, module, binary and tests |
| `rust-add-flag` | add-flag | Rust | add `--shout` to a small binary, before or after the name |
| `rust-implement-palindrome` | implement | Rust | fill in a `todo!()` to satisfy existing tests |
| `rust-fix-build` | fix-build | Rust | fix a type error; the empty case must return 0.0 |
| `rust-explain-panic` | explain | Rust | explain an out-of-bounds index, change nothing |
| `rust-write-test` | write-test | Rust | write tests that catch three broken implementations |
| `py-fix-median` | fix-test | Python | fix the median of even-length lists |
| `py-rename-fn` | rename | Python | rename a function across three modules and the tests |
| `py-add-flag` | add-flag | Python | add `--count N` (default 1) to an argparse script |
| `py-explain-mutable-default` | explain | Python | explain a shared mutable default argument |
| `py-implement-slugify` | implement | Python | implement `slugify` to satisfy tests |
| `py-fix-keyerror` | fix-test | Python | return the default for a missing key, keep falsy values |
| `py-fix-format-total` | fix-test | Python | fix a TypeError and format two decimals |
| `js-fix-capitalize` | fix-test | JavaScript | handle the empty string |
| `js-rename-export` | rename | JavaScript | rename an exported function across modules |
| `js-add-flag` | add-flag | JavaScript | add `--json` output to a word counter |
| `js-explain-pagination` | explain | JavaScript | explain `slice(start, start + size - 1)` |
| `sh-fix-count-lines` | fix-test | shell | fix a misspelled variable (checked on fresh data too) |
| `sh-add-dry-run` | add-flag | shell | add `-n` dry run to a cleanup script |
| `inspect-count-todos` | inspect | mixed | count TODO comments under `src/` only |
| `config-gitignore` | config | Python | write a `.gitignore`, checked with `git check-ignore` |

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

## Checking the runner

The runner is a workspace crate (`manthan-evals`), so `just check` covers it: formatting, clippy
(warnings as errors), the tests and cargo-deny. The tests include `tests/checkers.rs` (every checker against its reference solutions) and
`tests/mock_run.rs`: the `manthan-eval` binary against a scripted OpenAI-compatible server on
127.0.0.1 that solves three tasks and fails a fourth, checking pass rate, token and tool-call
counts, the tool-call error, the API key read from the named variable, and the JSON, markdown and
baseline files.
