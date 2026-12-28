# manthan-sandbox

The second, independent safety layer (ARCHITECTURE-PLAN §11.4): even a command the user
approved can write only inside the project (and temp) and reach only allowed hosts.

- [`Sandbox`] turns a command plus a [`SandboxPolicy`] into the command that runs it confined:
  `sandbox-exec` with a generated Seatbelt profile on macOS; on Linux `bwrap` when present,
  otherwise the `manthan` binary's hidden sandbox helper, which applies Landlock and a seccomp
  filter to itself and then runs the command; on Windows a helper that starts the command in an
  AppContainer with a restricted token.
- [`EgressProxy`]: a local HTTP(S) proxy on a loopback port chosen by the OS. Sandboxed
  commands get `HTTP_PROXY`/`HTTPS_PROXY` pointing at it; direct network is blocked by the OS
  sandbox; the proxy lets through only hosts in the [`DomainAllowList`].
- [`detect`] picks the mechanism for this machine and reports [`SandboxStatus`].
- The escape-attempt suite lives in `tests/escape/` and runs per OS in CI.

Contract: `docs/specs/agent-settings.md` § Sandbox. Decision record: ADR-0025.

## Unsafe code

Forbidden, as in the whole workspace, except later in `src/windows/` (AppContainer and token
calls through `windows-sys`), which will deny it at crate level and allow it in that module
only, each block one Win32 call with a `// SAFETY:` comment, as `manthan-os` does. macOS and
Linux need none: Seatbelt is a separate program, and Landlock and seccomp are applied through
safe APIs by the helper process to itself before it executes the command.

## Where it is tested

macOS: locally and in CI. Linux: in CI, and locally in a Linux container (tests only). Windows:
built and tested in CI only.
