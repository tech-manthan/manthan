---
title: Sandbox
description: How the manthan agent confines the commands it runs on macOS, Linux and Windows, what each system enforces, and how to test it.
sidebar:
  order: 6.5
---

:::note[Early release]
The sandbox is off by default (`[sandbox] enabled = false`). Keys may still change before the
first release.
:::

With the sandbox on, the `bash` tool starts its shell inside an OS sandbox. Every command the
agent runs, and everything those commands start, then has these limits:

- **Files.** Commands can read everywhere except a list of secrets. They can write only to the
  project, the extra writable folders and, if allowed, the temp folder.
- **Protected files.** Inside every writable folder these stay read-only: `.manthan/settings*.json`,
  `.manthan/mcp*.json`, `.git/hooks/` and `.git/config`. A command cannot change the agent's own
  permissions, add an MCP server, or plant a git hook that runs later outside the sandbox.
- **Secrets.** `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.kube`, `~/.docker/config.json`, `~/.netrc`,
  `~/.git-credentials`, `~/.npmrc`, `~/.pypirc`, the cloud and `gh` CLIs' credentials, the
  keychains, Manthan's own `credentials.json` and session database, and the project's top-level
  `.env*` files cannot be read.
- **Network.** There is none, unless hosts are allowed. Allowed hosts are reached only through a
  local egress proxy that checks each host against `sandbox.network.allowedDomains`.

Read-only tools (Read, Grep, Glob) and edits made by the agent's own Edit and Write tools are
checked by the [permission rules](../permissions/), not by the sandbox.

## Turning it on

In `~/.manthan/config.toml`:

```toml
[sandbox]
enabled = true                 # use the OS sandbox at all
fail_closed = true             # sandbox unavailable: ask before running unconfined (false: run, with a warning)
linux_mechanism = "auto"       # Linux: "auto" (bubblewrap if usable, else Landlock), "bubblewrap" or "landlock"
egress_proxy = true            # start the proxy when some host is allowed (false: no network at all)
proxy_max_body_bytes = 67108864  # largest plain-HTTP request or response the proxy relays (CONNECT tunnels are not limited)
```

Settings files cannot turn the sandbox on while `enabled = false` here, but a settings file can
turn it off for a project with `"sandbox": { "enabled": false }`.

The `sandbox` keys of the [settings files](../settings/#settingsjson-permissions-per-user-and-project):

```json
{
  "sandbox": {
    "enabled": true,
    "autoAllowBashIfSandboxed": false,
    "allowUnsandboxedCommands": true,
    "excludedCommands": ["docker:*"],
    "writableRoots": ["~/.cache/my-tool"],
    "network": {
      "allowedDomains": ["crates.io", "*.crates.io", "github.com"],
      "deniedDomains": ["gist.github.com"],
      "allowLocalBinding": false
    }
  }
}
```

| Key | Effect |
|---|---|
| `enabled` | `false` turns the sandbox off for this layer's scope |
| `autoAllowBashIfSandboxed` | in `default` and `accept-edits` modes, commands that run in the sandbox run without asking when no rule asks or denies, except the always-ask commands below |
| `allowUnsandboxedCommands` | after the sandbox blocked a command, the agent may ask you to rerun it outside the sandbox (`false`: the command just fails) |
| `excludedCommands` | commands, as rule patterns (`docker:*`), that always run outside the sandbox, after the normal approval |
| `writableRoots` | extra writable folders, absolute or starting with `~/` |
| `network.allowedDomains` | hosts the proxy lets through: `example.org`, or `*.example.org` for its subdomains. Merged from all layers |
| `network.deniedDomains` | hosts never let through, even when allowed elsewhere |
| `network.allowLocalBinding` | let commands listen on loopback ports (dev servers); not enforced by every system yet, see [Limits](#limits) |

Folders from `permissions.additionalDirectories` are writable too. In `plan` mode nothing in the
project is writable.

## What each system enforces

| | macOS | Linux: bubblewrap | Linux: Landlock + seccomp | Windows |
|---|---|---|---|---|
| Mechanism | Seatbelt (`sandbox-exec`) | `bwrap` in new namespaces, plus a seccomp filter | Landlock and seccomp, applied by `manthan sandbox-exec` to itself | AppContainer, restricted token, Job Object |
| Needs | macOS 13 or later | `bwrap` on `PATH`, unprivileged user namespaces | Linux 5.13 or later with Landlock enabled | Windows 10 1809 or later |
| Writes only to the allowed folders | yes | yes | yes | yes |
| Protected files inside the project | yes | yes | **no**: Landlock cannot carve exceptions out of a writable folder | **no** |
| Secrets unreadable | yes | yes | yes | yes: only the granted folders and system files are readable at all |
| Network through the proxy only | yes | yes (its own network namespace; the proxy is reached through a socket) | from Linux 6.7 (Landlock TCP rules); older kernels allow no hosts | no: allowing hosts is refused, see [Limits](#limits) |
| No network at all | yes | yes | yes | yes |
| Signals to processes outside | refused | refused (own PID namespace) | refused from Linux 6.12 | refused |
| New namespaces, mounts, `ptrace`, kernel modules, `io_uring` | refused | refused | refused | — |

`manthan sandbox-exec` is a hidden subcommand: the sandbox runs the `manthan` binary itself with it
to confine a command. It is not meant to be typed.

## When the sandbox blocks a command

A command that hits a limit fails as it would without permission (`Operation not permitted`,
`Permission denied`, or `403` from the proxy). The result the model sees then ends with a line such
as:

```text
[blocked by the sandbox: an operation outside what the sandbox allows was refused (sh: /etc/hosts: Operation not permitted); writes are limited to the project and temp, and secret files cannot be read]
[blocked by the sandbox: the network proxy refused registry.npmjs.org (not in sandbox.network.allowedDomains)]
```

With `allowUnsandboxedCommands` on, the agent can then ask you: *"The sandbox blocked this
command (…). Run it outside the sandbox, without its limits on files and network?"*. You decide
each time. To reach a new host, add it to `network.allowedDomains`; the running proxy picks up the
change without a restart.

When the sandbox is turned on or off, or its folders change, the shell restarts and says so:
exported variables and functions from earlier commands are gone.

## Auto mode

Auto mode (see [Modes](../modes/)) needs the sandbox. It is refused when the sandbox is off or not
available on this machine, and the reason is shown. In auto mode a command that runs in the
sandbox runs without asking, unless a rule asks or denies, or it is one of these always-ask
commands:

- `git push`, `git reset --hard`, `git clean -f`, `git send-email`;
- `rm -r` outside the temp folder, `sudo`, `su`, `doas`, `dd` to a device, `mkfs`, `shutdown`;
- publishing: `cargo publish`, `npm publish`, `twine upload`, `gem push`, `docker push`, `gh release create`, …;
- deployment and infrastructure: changing `kubectl`, `helm`, `terraform` and `pulumi` commands,
  cloud and deploy CLIs (`aws`, `gcloud`, `az`, `vercel`, `fly`, …);
- sending data out: `curl` and `wget` with a body, upload or non-GET method, `ssh`, `scp`,
  `rsync` to another machine, sending mail;
- `gh pr create`/`merge`/`comment`, `gh issue create`, `gh api`, and other `gh` commands that change something.

Commands are split at `;`, `&&`, `||`, pipes and `$(...)`, and wrappers such as `env`, `timeout`
and `nice` are looked through, so a dangerous command cannot hide inside another one.

## Checking it

`/sandbox` shows the sandbox of the running session: whether commands are confined, the
mechanism, the folders commands may write, the network rule and its proxy, the hosts the proxy
refused so far, and the sandbox settings (`[ui] sandbox_command = false` switches it off).

`/doctor` has a `sandbox` line: off, on with the mechanism, or on but not available with the cause
and what to change. For example, on Linux without bubblewrap and with an old kernel it says
`on but not available: Linux 5.4 is older than 5.13, which Landlock needs; install bubblewrap
instead`.

## Limits

- **Linux with Landlock** cannot keep the protected files read-only inside the project; install
  bubblewrap for that. Before Linux 6.7 it cannot limit connections to the proxy, so allowing
  hosts is refused; before 6.12 it does not stop signals to other processes.
- **Linux with bubblewrap** keeps the whole `.manthan` folder read-only (not only the settings and
  MCP files), because bubblewrap cannot protect a file that does not exist yet. If `.manthan` or
  `.git/hooks` is missing, an empty read-only folder takes its place while a command runs, and the
  empty folder stays in the project afterwards.
- **Windows** cannot route the sandbox's network through the proxy: an AppContainer reaches
  loopback only with an administrator's exemption. A policy that allows hosts is refused (no hosts
  means no network, which works). Protected files inside the project and denied files inside a
  granted folder are not enforced.
- **`allowLocalBinding`** is not enforced yet: on macOS listening is refused, on Linux with
  bubblewrap a server listens inside the sandbox's own network only.
- The proxy sees host names, not the traffic inside HTTPS tunnels. An allowed host can still be
  used to send data out.
- The proxy refuses host names that resolve only to local addresses, unless the list names
  `localhost` or the address itself.

## For contributors: testing the sandbox

The sandbox crate has unit tests, golden files of the generated Seatbelt profiles and
bubblewrap arguments (`crates/manthan-sandbox/tests/golden/`; rewrite them with
`MANTHAN_UPDATE_GOLDEN=1` after an intended change and review the diff), proxy tests against local
servers, and an escape suite (`crates/manthan-sandbox/tests/escape/`) with one module per system
that tries to get around each limit.

```sh
cargo test -p manthan-sandbox                         # on the system you are on
MANTHAN_SANDBOX_REQUIRE=1 cargo test -p manthan-sandbox   # an unavailable mechanism fails instead of skipping
cargo test -p manthan-tools --test bash_sandbox       # the bash tool through the sandbox
```

### CI

The CI workflow's `sandbox` job runs `cargo test -p manthan-sandbox --locked` on
`ubuntu-latest`, `windows-latest` and `macos-15-intel` with `MANTHAN_SANDBOX_REQUIRE=1`, so a
test gated to one system can never silently skip there, plus the bash tool tests on Linux and
macOS. On Ubuntu it installs bubblewrap with apt and sets
`kernel.apparmor_restrict_unprivileged_userns=0` for the run: Ubuntu 24.04 lets only programs
with an AppArmor profile create user namespaces, and bubblewrap needs one. Landlock and seccomp
need no set-up there.

### Linux tests on a Mac

Use a Linux container (tests only: inference always runs natively). From the repository root:

```sh
docker run --rm -it \
  --security-opt seccomp=unconfined --security-opt apparmor=unconfined \
  -v "$PWD":/src -w /src -e CARGO_TARGET_DIR=/tmp/target \
  rust:1-bookworm \
  sh -c 'apt-get update && apt-get install -y --no-install-recommends bubblewrap && cargo test -p manthan-sandbox --locked'
```

The image is about 1.5 GB and is pulled once. `seccomp=unconfined` lets bubblewrap create its
namespaces inside the container. Docker Desktop's kernel may not enable Landlock; without
`MANTHAN_SANDBOX_REQUIRE=1` those tests then skip and say why. The container is removed when the
run ends (`--rm`).
