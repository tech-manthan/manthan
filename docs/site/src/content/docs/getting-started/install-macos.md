---
title: Install on macOS
description: Build Manthan Server and install llama-server with Metal on a Mac.
sidebar:
  order: 1
---

By the end of this page you will have a `manthan-server` binary and a Metal build of
`llama-server` on your Mac. There are no prebuilt Manthan releases yet, so you build it from
source.

Manthan runs models natively with Metal. Do not run it in Docker on a Mac: Docker cannot use
the Mac's GPU.

## Before you start

- A Mac with Apple silicon.
- [Homebrew](https://brew.sh).
- A copy of the Manthan source repository.

## Steps

1. **Install the tools.** From the repository root, run the setup script. It installs what is
   missing through Homebrew (llama.cpp with Metal, `just`, Node.js and others) and the Rust
   toolchain pinned in `rust-toolchain.toml`, then prints the versions:

   ```bash
   scripts/setup-mac.sh
   ```

   Run `scripts/setup-mac.sh --check` to only report what is missing.

2. **Check llama-server.** It must list the Metal device:

   ```bash
   llama-server --version
   llama-server --list-devices
   ```

3. **Build the web console** (optional but recommended). The admin console and the sign-in
   pages are built with Node.js and embedded into the server binary at compile time:

   ```bash
   just web
   just docs     # this documentation, served at /docs
   ```

   If you skip this, the server still builds and runs, but its web pages show a placeholder.
   After you rebuild the console or the docs, rebuild the server too.

4. **Build the server:**

   ```bash
   cargo build --release -p manthan-server
   ```

   The binary is `target/release/manthan-server`. Copy it somewhere on your `PATH` if you like.

5. **Check it runs:**

   ```bash
   target/release/manthan-server version
   ```

## Memory on a 16 GB Mac

Keep the model plus its context cache under about 8–9 GB: a 4–8B model in 4-bit, serving 2–4
requests in parallel. The server enforces this with the flag `models.memory_budget_mb`
(default 9216 MB); see [Models](../../admin/models/).

## Next

[Run the server for the first time](../first-run/). To run it in the background at login, see
[Run as a service](../run-as-service/).
