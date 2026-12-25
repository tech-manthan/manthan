# Phase 2 report: Manthan Agent + CLI MVP

**Status:** **approved by the user on 2026-12-25** ("yeah cli working you can test also", then "if phase 2 done, start the phase 3"). All workstreams merged to `main`.
**Date:** 2026-12-25. Demos were run against the live Manthan Server on this Mac (`qwen3-4b`, from `main` at `84a93d9`), with a debug build of `manthan` from the same commit. Evidence files are in [`PHASE-2-evidence/`](PHASE-2-evidence/). They contain no keys, host names or local paths: the sample repository is shown as `<repo>`.

## Summary

The `manthan` coding agent works end to end on the Mac with the 4B local model. In the terminal interface it found and fixed a seeded bug in a sample Python project. It asked before the edit (showing the diff) and before running the tests (showing the command), and the tests passed. This worked on the first attempt, in 26 s. `manthan exec --output stream-json` works from a shell script. Interrupting a run and resuming it work for real. Fork exists in the engine and the store but has no command yet. Deny rules held against 196 chaining and disguise attempts in each of the four modes. The eval baseline is 12 of 22 tasks.

The weak point is the model, not the agent. On the same task with `exec`, `qwen3-4b` sent six edits with the wrong indentation before one matched. It recovered, but it needed 63k tokens and two compactions to get there: the server gives the model an 8k context window.

## Exit criteria

| # | Criterion | Result | Evidence |
|---|---|---|---|
| 1 | `manthan`, connected to Manthan Server, fixes a seeded bug end to end with the local model: it reads, edits, runs the tests and asks permission for the edit and the command | ✅ (connected with an API key, not the device login) | TUI in a pseudo-terminal, answered with `y` by a script ([`drive.py`](PHASE-2-evidence/drive.py)). The model used glob, grep and read, then edited. It asked "Allow edit?" with the diff and "Allow bash?" for `python3 -m unittest test_stats.py`: `Ran 2 tests … OK`, turn `completed`, 2 approvals, 13.3k tokens in, 26 s, first attempt. Screens rebuilt from the terminal output: [`c1-tui-screens.txt`](PHASE-2-evidence/c1-tui-screens.txt). Transcript: [`c1-transcript.txt`](PHASE-2-evidence/c1-transcript.txt). Diff: [`c1-fix.diff`](PHASE-2-evidence/c1-fix.diff). Sample repo: [`c1-sample-repo/`](PHASE-2-evidence/c1-sample-repo/). The CLI used a Manthan Server API key (`api_key_env`), because the device login needs a person to approve it in a browser. The device login is covered by automated tests (2.F, and Phase 1 criterion 3). Trying it is part of criterion 7. |
| 2 | Deny rules can't be bypassed by command chaining (tests) | ✅ | `manthan-permissions/tests/engine.rs`: `deny_rules_cannot_be_bypassed_in_any_mode` runs 196 attempts in each of the four modes. They cover `&&`, `;`, `\|\|`, pipes, newlines, `$(…)`, backticks, subshells, groups, control flow, functions, process substitution, heredocs, wrappers (`env`, `sudo`, `xargs`, `sh -c`, `eval`, `find -exec`, …), quoting and path tricks, and `git push` and `curl` in disguise. Also `secrets_stay_denied_in_every_mode`, `no_false_denies_for_lookalikes`, `settings_layers_merge_and_deny_wins` and `untrusted_project_settings_only_tighten`. Run on 2026-12-25: 25 passed, plus 16 unit tests: [`c2-deny-tests.txt`](PHASE-2-evidence/c2-deny-tests.txt). |
| 3 | Interrupt, resume and fork work | ✅ interrupt and resume (tests and a real run). Fork: engine and store only | Real run: `manthan exec` stopped with SIGINT after 6 s exits 130, and the transcript records the turn as `interrupted`. `manthan exec --resume <thread>` then answered from the files read in the interrupted turn, without reading them again. Tests: `interrupt_mid_stream_keeps_a_consistent_transcript`, `interrupt_mid_tool_cancels_it_and_skips_the_rest`, `esc_interrupts_a_running_command` (TUI), `ctrl_c_interrupts_a_hanging_request` (exec), `cancel_kills_the_whole_process_tree`, `resume_rebuilds_the_context_and_mode_and_model_changes_persist`, `transcripts_round_trip_and_resume_in_a_new_process`, `fork_cut_inside_a_turn_resumes_cleanly`, `fork_copies_through_the_item_and_is_independent` and `fork_of_a_whole_thread_and_bad_fork_points`. All pass: [`c3-interrupt-resume-fork.txt`](PHASE-2-evidence/c3-interrupt-resume-fork.txt). **Fork has no `manthan` command or slash command yet**, so it cannot be tried by hand. |
| 4 | `manthan exec --output stream-json` works in a script | ✅ | [`c4-stream-json.sh`](PHASE-2-evidence/c4-stream-json.sh) runs `exec` with `--allow 'Edit(stats.py)' --allow 'Bash(python3 -m unittest:*)'` on a fresh copy of the buggy repo. It parses the events with `jq`: each tool call and result, counts by type, the final status and the answer. Output: [`c4-stream-json-output.txt`](PHASE-2-evidence/c4-stream-json-output.txt). Exit 0, turn `completed`, tests pass afterwards. 2,093 `item_delta`, 61 `item_completed`, 20 `token_usage` and 2 `compacted` events. |
| 5 | Same task with the Anthropic/OpenAI provider | ⏭️ skipped | No Anthropic or OpenAI key was supplied. The providers are tested against recorded responses (`manthan-providers/tests/adapters.rs`). |
| 6 | Eval baseline recorded | ✅ | [`evals/baselines/2026-12-24-qwen3-4b.md`](../../../evals/baselines/2026-12-24-qwen3-4b.md): **12/22 (54.5 %)**, 312 model calls, 116 tool-call errors out of 300 tool calls, 3 timeouts at 600 s. |
| 7 | The user has tried it and approved | ✅ 2026-12-25 | The user tried the CLI against the live server and wrote "yeah cli working you can test also", then "if phase 2 done, start the phase 3". The coordinator then ran `manthan status` and `manthan exec --mode accept-edits` on a sample project with the release build: it fixed the seeded bug in 19 s. |

## What to try (criterion 7)

1. Build: `cargo build --release -p manthan-cli`.
2. `target/release/manthan login <your public_url>`, then approve the code on the device page.
3. In any small project: `manthan`. Ask for a change and answer the prompts: `y` once, `s` for this session, `a` always, `n` deny. Shift+Tab changes the mode, Esc interrupts, `/help` lists the commands.
4. `manthan sessions list`, then `manthan resume`.

## Workstreams

| WS | What | Merge on `main` |
|---|---|---|
| 2.0 | Contract: seven crates, protocol types with fixtures, traits and fakes, spec `agent-interfaces.md`, ADR-0018 | `4000e33` |
| 2.A | Providers: Manthan Server, Anthropic, OpenAI and OpenAI-compatible. Normalised tool calls and usage, retries with `Retry-After`, cache hints | `3cfe84e` |
| 2.B | Tools: read, write, edit, glob, grep, bash (persistent PTY shell, process-tree kill), web_fetch (no private addresses), todo; large outputs spill to a file | `a786ec3` |
| 2.C | Permission engine: four modes, allow/ask/deny rules, tree-sitter-bash analysis, built-in sensitive-path denies, approvals; adversarial review (13 bypasses fixed) | `23ce94b` |
| 2.D | Store: SQLite sessions with FTS5 search, JSONL transcripts with lock and torn-tail repair, fork, `AGENTS.md`/`CLAUDE.md` memory with imports | `62bfbf5` |
| 2.E | Agent loop: parallel reads, ordered writes, interrupt, queued messages, stable prefix, token meter, compaction, versioned prompts (`prompts/v1`) | `87ebda4` |
| 2.F | CLI and TUI: ratatui interface, `exec` (text/json/stream-json), device login, `status`, `resume`, `sessions`, `config`, trust prompt. First frame in 0.4 ms (release) | `241a016`; fixes F6/F7 in `f2c0d1b` |
| 2.G | Evals: 22 tasks in four languages with checkers, the `manthan-eval` runner, `just eval` | `7dff12c`, `07e7d2b`; baseline `2ed0f8d` |

`cargo test --workspace` on the report branch (2026-12-25): 1,152 passed, 0 failed, 3 ignored. Every workstream was reviewed by a separate reviewer before it merged, and the findings were fixed. No separate 2.V verifier pass was run: the demos in this report are the verification. All commits carry the user's git identity and no AI attribution.

## Also merged during Phase 2

These were asked for by the user and were not in the Phase 2 plan:

- **React web UI**, milestone 1 (shell, sign-in, overview, account, keys: `4fac4d7`) and milestone 2 (admin Models, Usage, People, invites, plans, Settings, flags, audit log: `2703d4d`). This replaces the Svelte UI (ADR-0019).
- **Sign-up no longer reveals existing accounts** (request 10, option B): `8117970`.
- **Documentation site** at `/docs` (Astro Starlight, generated flag/settings/API references): `066fe46`, content `9dcee7e`.
- **Production email** (SMTP with retries, branded multipart mail, status and test email in Settings, SES guides): `aceb5cf`.
- **Product website** (`web/site`) and its CI job: `5f13575`.
- **Server front page** at `/` and `GET /public/info`: `01c712d`.
- **Manthan logo** files: `5076fc6`.
- **Plan for the Manthan client libraries** (Python, TypeScript, Rust; Phase 3, 3.H): `84a93d9`.

## Known issues

- **Small context with the local model.** The server gives `qwen3-4b` an 8,192-token context window (`max_context` in `/v1/models`), and the agent's own prompt and tool schemas take a large part of it. Longer tasks compact early and often: the criterion 4 run compacted twice. This, and the model's edit mistakes, explain most baseline failures (116 tool-call errors, three timeouts). A larger context or a bigger model on better hardware should help more than agent changes.
- **The 4B model gets edit indentation wrong.** In the criterion 4 run it sent six edits that did not match before it succeeded. The edit tool's error message ("Lines 4-6 match when indentation and trailing … ignored") is what let it recover.
- **Repeated lines in the approval box.** The prompt shows the summary, the reason and the path or command, which often say the same thing three times (see `c1-tui-screens.txt`). This is cosmetic and should be tidied in Phase 4.
- **Flaky test:** `aliases_never_carry_over_to_a_later_command` (`crates/manthan-tools/tests/bash.rs`) failed once under heavy load and passed on rerun (request 138).
- **Fork has no command** (see criterion 3).
- **Token counts are estimates** for Manthan Server until it has a `/v1/tokenize` route (request 99).
- **Not demonstrated by hand:** the device login from the CLI against the live server, and the Anthropic/OpenAI providers (criterion 5).

## Decisions for the user

1. ~~Try the CLI and approve Phase 2~~: approved 2026-12-25.
2. **Where "always allow in this project" saves the rule** (requests 93, 115). Kept as recommended unless the user says otherwise. Today it goes to your own git-ignored file (`.manthan/settings.local.json`), so one person's approval is not shared with everyone who clones the project. Recommendation: keep that.
3. **Trusting a cloned project's settings** (requests 106, 116). Kept as recommended unless the user says otherwise. A repository can ship settings that loosen the rules, for example "run any command without asking". Today the CLI asks "Trust this folder?" once. Until you say yes, those settings can only make things stricter. Recommendation: keep that.
4. ~~The "Runs on Manthan" footer~~ (request 136): decided 2026-12-25. Admins may turn it off; the licence is FSL-1.1-ALv2.
5. **Anthropic/OpenAI check** (criterion 5): supply a key if you want this tested, or leave it skipped.

Other open request rows need no decision from you. They are notes and follow-ups for the coordinator or later phases:

- Phase 2 spec notes and follow-ups: 96–105, 107–111, 113, 114, 117, 118. Some of them, for example 109, were partly settled by review fixes and only need to be closed.
- Web UI API gaps: 120, 122–124, 127, 128, 135, 137.
- Email: 130 (a contract review at merge) and 131 (follow-ups).
- The website CI job: 134.
- The Phase 0 leftover: 31.

## Next phase

Phase 4 (Agent v1: OS sandbox and auto mode, MCP, hooks, skills, subagents, full context management, the app-server protocol) needs Phase 2 to be approved. Phase 3 (Server v1: login methods, organisations, GPU engines, cluster, web chat, client libraries) can start at any time, because it depends only on Phase 1. Phase 2 was approved on 2026-12-25 and the user asked for Phase 3 to start. Phase 4 starts when the user asks.
