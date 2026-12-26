# CLI audit: `manthan` driven in a terminal (2026-12-26)

The real `manthan` binary was run in a pseudo-terminal (a small VT emulator reading the screen
the way a terminal draws it) against two back ends, both on 127.0.0.1 only:

- a scripted OpenAI-compatible mock, one scenario per keyword (Markdown, long answers,
  `reasoning_content`, `<think>` left in the answer, an unclosed `<think>`, Unicode, very long
  lines, `finish_reason: length`, slow streams, 401/429/500/503, a stream cut off mid-way, bad
  chunks, `read`/`write`/`edit`/`bash` tool calls, unknown tools, bad arguments, empty answers,
  ANSI escapes in tool output);
- a throwaway Manthan Server on its own port with the 0.8B model (device login, `/doctor`,
  `/model`, real thinking through `reasoning_content`, `exec`).

Exercised: login, the TUI, `exec` (text, json, stream-json), every slash command menu, keys,
scrolling, resizing (60×20, 80×24, 100×30, 200×60), bracketed paste, Ctrl+C and Esc during a
stream, approvals, sessions and resume, thinking display, errors and reconnects, Markdown, exit
codes, `--help`, no terminal, `NO_COLOR`.

## Defects, most severe first

### High

| # | Defect | Repro |
|---|---|---|
| H1 | Thinking left in the answer as `<think>…</think>` (a vLLM worker without a reasoning parser) was shown as raw text in the TUI and printed by `exec` (text and json). An unclosed `<think>` showed the whole reasoning as the answer. | Mock sends `content` chunks `"<thi"`, `"nk>\nThe user…"`, `"</think>\n\nHi there!"`. Screen: `<think>` / `The user…` / `</think>` / `Hi there!`. `manthan exec go` printed the tags. |
| H2 | Keys typed while an approval question opened answered it. Typing `/cost` as a `write` call arrived took the `s` as "allow for the session" and added the session rule `Read(//)`. | Ask for a tool call, keep typing during the stream; the question opens mid-word and takes the next letter. |
| H3 | `/mode` + Enter ran `/model`: the menu sorted the longer `/model` first and Enter took the highlighted entry. | Type `/mode`, press Enter: the models list opens. |
| H4 | Markdown tables were run together into one paragraph of pipes and dashes. | Answer with a 3-column GFM table: one line `| Name | Value | … |------|…`. |
| H5 | Tabs vanished from tool output: `read` showed `1hello world readme` (the tab after the line number lost), `ls`-style output ran columns together. Other control characters (ESC, BEL, CR) went to the terminal. | Ask the mock for `read README.md`; or `bash` with `printf 'a\tb'`. |

### Medium

| # | Defect | Repro |
|---|---|---|
| M1 | Wrapped rows lost their indent: list items, nested items, quotes, thinking, tool output and notices continued at column 0. | 60×20, a list item longer than the line. |
| M2 | The status line was cut mid-word at 60–100 columns (`… tab complete · ente`, `turn ↑`). | 60×20, open the `/` menu. |
| M3 | `/model` and `/doctor` failed when a server's `/v1/models` left out optional `created` / `owned_by`. | Mock `/v1/models` without `created`: "could not read the model list". |
| M4 | `manthan` without a terminal: `terminal: Device not configured (os error 6)`, exit 1. | `manthan < /dev/null`. |
| M5 | `manthan exec … \| head` printed `stdout: Broken pipe (os error 32)` and exited 1. | `manthan exec -o stream-json go \| head -c 64`. |
| M6 | The context meter kept the old size after `/clear` and `/compact`. | Fill some context, `/clear`: the meter does not change. |
| M7 | Link targets were dropped: `[the docs](https://…)` showed only "the docs". | Answer with a Markdown link. |
| M8 | During an approval question the status said "working… Esc to interrupt", but Esc only denied and the turn went on to the next model request. | Open a question, press Esc: a second chat request follows. |
| M9 | A refused connection said `request failed: error sending request` without the address or cause. | Point a provider at a closed port. |
| M10 | `--help` was not wrapped to the terminal (lines cut mid-word at 60 columns) and opened with the crate description, not what the program does; exit codes were not listed anywhere. | `manthan --help` in a 60-column terminal. |
| M11 | `/model` without an argument awaited every provider's model list on the input loop: the UI froze while a slow server answered. | Slow `/v1/models`, type `/model`, Esc, Enter: keys do nothing until it answers. |
| M12 | A stream cut off mid-way said `protocol error: the stream ended without a finish_reason`. | Mock closes the connection after three chunks. |

### Low

| # | Defect | Repro |
|---|---|---|
| L1 | "press Ctrl+C again to quit" was added to the conversation for good. | Ctrl+C on an empty input, then type. |
| L2 | An empty answer (no content, no tool call) left no trace. | Mock answers `finish_reason: stop` with no content. |
| L3 | `manthan sessions list` said "1 turns". | A session with one turn. |
| L4 | Approval key labels could wrap between the key and its word (`[e]` at the end of one row, `edit` on the next). | 100-column approval prompt with a long rule suggestion. |

## Proposals (not done)

- Soft line breaks inside a paragraph are joined (CommonMark rule); many models mean them as
  line breaks. A setting to keep them would help.
- Done (see "Follow-ups done" below): redraw on every tick, the empty context meter after
  resume, retries with `max_retries = 0`, bad stream chunks retried, a 401 without a next step,
  the diff shown twice, TUI tests that could hang.
- `manthan "task"` (a positional prompt that opens the TUI with it) is a common habit from
  other tools.
- Emoji with modifiers (skin tones, ZWJ sequences) are measured as one width; some terminals draw
  them wider.

## Checked and fine

`NO_COLOR` (no colour SGR at all), bracketed paste including `\r` line endings, large paste
collapse, input history and Ctrl+R, resume replay, `exec` text/json/stream-json, exit codes 0, 1,
2, the `length` warning, Ctrl+O, device login against the throwaway server, `/doctor` all ok
against it, real model thinking through `reasoning_content`.

## Fixes

Every fix has a regression test that fails on the binary from before the fixes: the
end-to-end suite run against a `main` build (`MANTHAN_E2E_BIN=<old binary> cargo test -p
manthan-cli --test e2e`) fails 16 of 22 tests; the 6 that pass cover behaviour that already
worked (paste, approving a write, errors, `NO_COLOR`, resize, streamed reasoning).

| # | Fixed in | Tests |
|---|---|---|
| H1 | `7575b0b` (provider splits `<think>` while streaming; setting `think_tags`, default on), `a11ee4c` (stored answers with tags render as thinking) | e2e `think_tags_in_the_answer_show_as_thinking`, `exec_prints_the_answer_without_thinking_and_exits_by_status`, `a_resumed_session_shows_its_conversation`; providers `think_tags_in_the_answer_become_reasoning`, `an_unclosed_think_tag_is_reasoning`; unit tests in `manthan-providers/src/think.rs` (every chunk size 1–9, partial tags, multibyte); render `a_conversation_at_three_sizes` |
| H2 | `a11ee4c` (setting `ui.approval_key_delay_ms`, default 500) | e2e `keys_typed_as_a_question_opens_do_not_answer_it`; unit `early_keys_do_not_answer_a_question` |
| H3 | `a11ee4c` | e2e `a_command_typed_in_full_runs_that_command`; unit `a_command_typed_in_full_is_picked_over_longer_ones` |
| H4 | `a11ee4c` | e2e `markdown_tables_are_drawn_as_tables`; unit `tables_are_drawn_with_aligned_columns`, `long_table_cells_wrap_inside_their_column` |
| H5 | `a11ee4c` | e2e `tabs_in_tool_output_are_spaces_on_screen`; unit `tabs_and_control_characters_are_made_printable` |
| M1 | `a11ee4c` | e2e `wrapped_lines_keep_their_indent_on_a_narrow_terminal`; unit `continuation_rows_keep_the_indent`, `styled_pieces_of_one_word_stay_together` |
| M2 | `a11ee4c` | e2e `the_status_line_fits_narrow_terminals`; render snapshots at 60×20 |
| M3 | `7575b0b` | providers `model_lists_without_optional_fields_are_read`; e2e `slash_model_lists_the_models` (the mock omits the fields) |
| M4 | `84f88bc` | e2e `without_a_terminal_the_tui_says_to_use_exec` |
| M5 | `84f88bc` (exit 141, nothing on stderr) | e2e `exec_stops_quietly_when_its_reader_goes_away` |
| M6 | `a11ee4c` (`/clear` and `/compact`; resume left as a proposal) | unit `the_context_meter_follows_compaction_and_clear` |
| M7 | `a11ee4c` | unit `links_show_their_target`, `task_lists_show_their_boxes` |
| M8 | `a11ee4c` | e2e `esc_on_a_question_denies_and_stops_the_turn` (one chat request only); unit `esc_on_a_question_denies_and_interrupts` |
| M9 | `7575b0b` | providers `connection_failures_name_the_server_and_the_cause` |
| M10 | `84f88bc` | e2e `help_wraps_to_the_terminal` |
| M11 | `a11ee4c` | e2e `slash_model_lists_the_models` |
| M12 | `d688f5c` | e2e `a_stream_cut_off_midway_keeps_the_partial_answer` |
| L1 | `a11ee4c` | e2e `ctrl_c_twice_quits_and_the_reminder_is_not_kept`; unit `the_ctrl_c_reminder_is_a_status_note` |
| L2 | `a11ee4c` | e2e `an_empty_answer_says_so`; unit `an_empty_answer_gets_a_notice` |
| L3 | `4bf1dc8` | unit `one_turn_is_singular` |
| L4 | `a11ee4c` | unit `styled_pieces_of_one_word_stay_together`; render `an_approval_question_at_three_sizes` |

Test harness (`crates/manthan-cli/tests/support`): `pty.rs` runs the binary in a
pseudo-terminal with a clean environment and answers the terminal queries crossterm sends;
`screen.rs` is a VT model of the screen (alternate screen, SGR, OSC, bracketed paste); `chat.rs`
is a scripted OpenAI-compatible server on 127.0.0.1 that records requests. The 23 end-to-end
tests take about 2.2 s and passed five runs in a row. Render snapshots (`tests/render.rs`,
`tests/snapshots/`) draw a conversation, an approval question and the commands menu at 60×20,
100×30 and 200×60; `UPDATE_SNAPSHOTS=1` writes them anew.

Documentation updated: `cli/keyboard.md`, `cli/permissions.md`, `cli/settings.md`,
`cli/sign-in.md`, `cli/index.md` (`e8e5abf`).

## Hand re-check after the fixes

- Mock, 60×20: `<think>` answer shows "▸ Thought" and the answer only; the Markdown scenario
  draws the table with aligned columns, wrapped list rows indented, code block intact; status
  line whole. Typing `/cost` as a `write` question opened: the prompt said keys typed right away
  are ignored, nothing was granted, a later `n` denied and the turn finished.
- Throwaway server with the 0.8B model, 100×30: real thinking folds to "▸ Thought for under a
  second", the answer follows, the meter and turn usage show; Ctrl+D exits 0. `manthan exec`
  answered and exited 0.

## Follow-ups done (2026-12-26)

The proposals above that were taken up, on `ws/p3-cli-followups`. Each test fails before the
change and passes after: the new end-to-end tests were run against a `main` build
(`MANTHAN_E2E_BIN=<old binary>`): 5 of 26 fail there (the 4 new ones and the resume test that
gained the meter check), all 26 pass on the branch.

| Follow-up | Fixed in | What changed | Tests |
|---|---|---|---|
| Retries with `max_retries = 0` | `113a05e` | `providers.<name>.max_retries` is the one count: the provider retries before a stream starts, the agent only a stream that broke before anything was shown, and never again a call the provider already retried. `agent.stream_retries` still works, now as an optional override for broken streams. Documented on the CLI settings page | agent-core `max_retries_zero_means_no_retry_at_all`, `broken_streams_are_retried_up_to_max_retries`, `a_call_that_failed_before_streaming_is_not_retried_again`, `transient_errors_are_retried_with_a_warning_and_others_fail_the_turn`; e2e `max_retries_zero_sends_one_request`, `errors_are_shown_and_the_session_goes_on` (a 500 was answered by the agent's retry) |
| Bad stream chunks retried | `113a05e` | A stream event that does not parse is a protocol error, not retried; the message quotes what came (`the server sent a stream event that could not be read (…): "<html>…"`). A stream cut off early is a broken connection (`Unavailable`), which may be retried | agent-core `an_unreadable_stream_is_not_retried`; providers `an_unreadable_chunk_is_a_protocol_error_that_quotes_it`, `a_stream_cut_before_finish_is_a_broken_stream`; e2e `an_unreadable_chunk_is_not_retried_and_says_what_came` (with `stream_retries = 3`) |
| 401 without a next step | `c3fa646` | Each provider is wrapped so authentication failures end with the fix: `run \`manthan login\` to sign in again` (Manthan Server login), `check the API key in <VAR>`, or set `api_key_env`. `manthan exec` exits `2` for it, like a missing login (help text and docs say so) | unit `each_kind_of_login_gets_its_own_next_step`, `only_authentication_failures_get_the_hint_and_only_once`, `the_wrapper_adds_the_hint_before_and_inside_a_stream`; e2e `a_rejected_login_says_to_run_manthan_login` (TUI and exec exit 2) |
| Context meter empty after resume | `17d4e90` | `turn_completed` transcript entries keep the turn's last context fill; resume starts the meter from it, adjusted by a later summary or `/clear`. Sessions saved before this fill it after their next turn | unit `a_resumed_session_fills_the_context_meter`; agent-core `the_turn_entry_keeps_the_context_fill`; e2e `a_resumed_session_shows_its_conversation` (meter on screen at once) |
| Redraw on every tick, whole conversation per frame | `bdf65f3` | The loop draws only after something changed (no spinner or clock moves by itself); rendered blocks are kept by block content, width, colour and the settings they depend on | tui `an_idle_screen_is_not_redrawn_on_every_tick` (10 frames in 2 s idle before, 0 after; a key draws 1); render `a_frame_renders_only_the_blocks_that_changed` (2,400 blocks: a second frame renders 0, a streaming answer 1, a new width all; screens equal to a fresh render); measurement `frame_time_of_a_long_conversation` (ignored, run by hand) |
| Diff shown twice | `a0e5bdf` | While a file change waits for its answer, the question shows the diff and the tool block says "the change is shown in the question below"; after the answer the block shows the diff again. No setting: the approval box already decides what it repeats (`shown_once`) without one | render `an_approval_question_at_three_sizes` (diff once at 60×20, 100×30, 200×60; snapshots updated) |
| TUI tests could hang | `b1440c6` | Every wait for an approval answer, and for a turn and the loop to end, in `tests/tui.rs` gives up after 20 s with a message | tui `a_wait_that_never_ends_fails_the_test` |

Frame time, 2,000 messages (2,400 blocks) at 100×30, debug build on the test Mac
(`cargo test -p manthan-cli --test render -- --ignored --nocapture frame_time`):

| | Before | After |
|---|---|---|
| First frame | 45 ms | 47–83 ms (fills the cache) |
| Each later frame | 47 ms | 1.6–2.1 ms |
| While the last answer streams | 47 ms | 1.7–2.7 ms |
| Frames drawn in 2 s idle | 10 | 0 |

What is left of a frame is hashing each block to see whether it changed. Contract notes for the
specs are requests 280–282 in `docs/phases/requests.md`.
