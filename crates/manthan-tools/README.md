# manthan-tools

The `Tool` trait and the built-in tools (`builtin(config)`):

| Tool | Kind | Permission target | Notes |
|---|---|---|---|
| `read` | read | path (read); none for a spill handle | line window (`offset`, `limit`), `cat -n` style numbers, long lines cut, binary refused, accepts spill handles |
| `write` | edit | path (write) | creates parents; preview is a unified diff |
| `edit` | edit | path (write) | exact match, unique unless `replace_all`; CRLF files match LF input; hints for whitespace and line-number mistakes; preview is a unified diff |
| `glob` | read | search root (read) | gitignore-aware, hidden skipped, sorted, capped at `max_results` |
| `grep` | read | search root (read) | ripgrep libraries; `content` / `files_with_matches` / `count`, context, glob filter |
| `bash` | execute | command + the shell's cwd | persistent POSIX shell per thread in a PTY, timeout, live output, ANSI stripped |
| `web_fetch` | network | url | HTML to markdown, size cap, same-host redirects only |
| `todo` | internal | none | replaces the session plan (`ctx.todos`) |

Output above `tools.max_output_bytes` is saved under `ctx.spill_dir`; the model gets head +
tail + "N lines omitted, read with handle X". `edit` and `write` refuse a file that changed on
disk since the thread read it (`tools.check_file_changed`).

`bash` needs a POSIX shell (`tools.shell`, else `$SHELL`, else `/bin/sh`). On Windows set
`tools.shell` to Git Bash, MSYS2 or WSL `bash.exe`; `cmd.exe` and PowerShell are refused with a
message for the model. Its tests run on Unix only.

Golden files: `tests/golden/`; regenerate with `UPDATE_GOLDEN=1 cargo test -p manthan-tools`
and review the diff. Fakes (`FakeTool`, `testing::context`) are in `testing`, behind the
`test-util` feature.

Owner: workstream 2.B. Contract: `docs/specs/agent-interfaces.md` § Tools.
