# ADR-0025: OS sandbox per platform: Seatbelt, bubblewrap or Landlock+seccomp, AppContainer; egress through a local proxy

- **Status:** Accepted
- **Date:** 2026-12-29
- **Deciders:** coordinator (Phase 4.0 contract step), within ARCHITECTURE-PLAN §7.3, §11.3

## Context

Auto mode and safe unattended runs need shell commands, hooks and stdio MCP servers confined to
the project and to allowed hosts, on macOS, Linux and Windows, without `unsafe` in the agent.

## Decision

- One `Sandbox` trait in `manthan-sandbox` that rewrites a `CommandSpec` for a `SandboxPolicy`.
- macOS: `sandbox-exec` with a profile generated per policy (deny default).
- Linux: `bwrap` when present and usable; otherwise our hidden `sandbox-exec` subcommand applies
  Landlock (`landlock` crate) and a seccomp filter (`seccompiler`), then execs. Both crates
  have safe APIs, so the workspace stays `unsafe_code = forbid`.
- Windows: the hidden subcommand creates an AppContainer with a restricted token in a Job Object;
  any Win32 calls live in `manthan-os` (its existing exception for platform code).
- Network: none, or an egress proxy on loopback with an OS-chosen port that allows CONNECT and
  plain HTTP only to listed hosts (no TLS interception); full access only by explicit policy.
- `fail_closed` (default): when the sandbox is wanted but unavailable, commands ask instead of
  silently running unconfined. Off by default (`[sandbox] enabled = false`).
- Tests: macOS locally and in CI; Linux in CI and in a local Linux container (tests only, never
  inference); Windows in CI only. An escape suite per OS.

## Consequences

- Behaviour differs slightly per OS (Seatbelt cannot hide reads as finely as Landlock); the spec
  lists what each guarantees and the escape suite checks it.
- `sandbox-exec` is deprecated by Apple yet still shipped and used by other agents; if it goes,
  the trait allows a replacement.

## Alternatives considered

- **Containers (Docker/Podman) for every command:** slow, not available on every machine, and
  the Mac rule forbids Docker for inference (tests only would still need a native path).
- **Raw libc/seccomp syscalls:** needs `unsafe`.
