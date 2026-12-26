---
title: Running code in the chat
description: Step by step, build the sandbox image and let the chat's model run Python and JavaScript in a locked-down container, with the limits and the security model.
sidebar:
  order: 32
---

With **Run code** on, the model can write a short Python or JavaScript program, run it and use
the result: a calculation, a quick test of some code, turning a CSV into a table. The person
sees what the program printed and can download the files it wrote.

The code never runs inside Manthan Server. Each run gets a new, throwaway container that has
no network and is removed when the run ends.

## Before you start

- **Docker or Podman** on the machine that runs Manthan Server, usable by the account the
  server runs as. On Linux, add that account to the `docker` group, or use rootless Podman.
- **The flag** `chat.tools.run_code.enabled`. It is off by default.

## 1. Build the sandbox image

The image is in the repository at `deploy/docker/sandbox`: Python 3 and Node.js, no package
manager, a small runner script, and a user without privileges. Build it on the server machine:

```bash
just sandbox-image
# the same as:
docker build -t manthan-sandbox:latest deploy/docker/sandbox
```

The image is about 350 MB. The server never pulls it from a registry (`--pull never`), so it
must exist on the machine. Check it:

```bash
docker image ls manthan-sandbox
```

With Podman, build with `podman build -t manthan-sandbox:latest deploy/docker/sandbox`.

## 2. Tell the server how to start it

The defaults work with Docker and the image above. To change them, add a `[chat.run_code]`
section to the config file and restart:

```toml
[chat.run_code]
container_cli = "docker"          # or "podman", or a full path
image = "manthan-sandbox:latest"
timeout = "20s"                   # then the container is killed and removed
memory_mb = 256
cpus = 1.0
max_concurrent = 4                # runs at once on this server
max_concurrent_per_user = 1       # runs at once per person
```

Every key, with its default, is in the [settings reference](../../reference/settings/#cfg-chat.run_code.container_cli).

## 3. Turn it on

In the console, open **Settings → Web chat** and turn on **Run code in a sandbox** for everyone or for the
plans that should have it. Or in the config file:

```toml
[[flags.rules]]
flag = "chat.tools.run_code.enabled"
match = { plans = ["team"] }
value = true
```

People then see **Run code** in the chat's **Tools** menu. To try it, turn it on and ask:
"Use Python to work out the 30th Fibonacci number."

## Stronger isolation on Linux: gVisor

A container shares the host's kernel. For code from people you do not fully trust, run the
sandbox under [gVisor](https://gvisor.dev), which puts its own kernel between the program and
yours. Install `runsc` as the gVisor docs describe, register it with Docker, then set:

```toml
[chat.run_code]
runtime = "runsc"
```

Docker Desktop on a Mac already runs containers inside a small virtual machine, and gVisor is
not available there.

## The security model

Each run starts a container with:

- **No network** (`--network none`): the program cannot reach your network or the internet.
- **A read-only file system**, except a small work directory (`work_mb`, default 64 MB) and a
  16 MB `/tmp`, both in memory.
- **No privileges**: a user without rights (uid 65534), every Linux capability dropped, and no
  way to gain new ones.
- **Limits**: memory (`memory_mb`, no swap), CPU (`cpus`), processes (`pids_limit`), open files,
  and the wall-clock `timeout`.
- **No logs kept** by the container engine, and the container is removed after the run, also
  when it times out or the person stops the answer.

Only these come back: the exit code, stdout and stderr (each cut at `max_output_bytes`), and the
files the program wrote under `out/` (at most `max_files`, each at most `max_file_bytes`). The
model's program and its input files are size-capped too (`max_code_bytes`, `max_input_files`,
`max_input_bytes`).

When all `max_concurrent` slots are in use, or the person already has
`max_concurrent_per_user` runs going, the model is told the sandbox is busy and the line in the
chat says so. If the container engine is missing or the image is not built, the model is told
that code cannot run right now.

## What is recorded

Every run writes an audit row, `chat.run_code`, with who ran it, in which conversation, the
language, the result, the exit code, the time it took and the size of the code. The code
itself is never written to the audit log. The metrics `manthan_chat_code_runs_total{result}`
(`ok`, `failed`, `timeout`, `busy`, `unavailable`, `invalid`, `cancelled`) and
`manthan_chat_code_run_seconds` show how much it is used.

## Troubleshooting

- **"Code cannot run right now"**: run `docker image ls manthan-sandbox` and
  `docker info` as the server's user. The image must exist and the engine must answer.
- **Runs stop at the time limit**: raise `timeout`, or ask the model for less work per run.
- **Leftover containers**: there should be none. `docker ps -a --filter label=manthan.sandbox=1`
  lists them; `docker rm -f` removes them.
