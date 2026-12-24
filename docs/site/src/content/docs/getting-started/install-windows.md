---
title: Install on Windows
description: Build Manthan Server and install a llama-server build for your GPU on Windows 10 or 11.
sidebar:
  order: 3
---

By the end of this page you will have `manthan-server.exe` and a `llama-server.exe` build that
uses your GPU (or the CPU). There are no prebuilt Manthan releases yet, so you build Manthan from
source.

:::note
Manthan Server is built and tested on Windows in CI, and the service installer is dry-run there.
A real install on a Windows GPU machine has not been tried yet.
:::

## Steps

1. **Install Rust** with [rustup](https://rustup.rs) (it also asks you to install the Visual
   Studio C++ build tools). When you build in the repository, rustup reads `rust-toolchain.toml`
   and installs the pinned compiler version.

2. **Install llama-server.** From the llama.cpp GitHub releases page, download the build for your
   hardware: CUDA for NVIDIA, Vulkan for AMD, Intel or NVIDIA, or CPU. Check it:

   ```powershell
   llama-server.exe --version
   llama-server.exe --list-devices
   ```

   Note its full path: you will put it in the config as `backends.llama_server.binary`.

3. **Build the web console** (optional but recommended). Install Node.js, then from the
   repository root:

   ```powershell
   cd web\admin; npm ci --ignore-scripts; npm run build; cd ..\..
   cd docs\site; npm ci --ignore-scripts; npm run build; cd ..\..   # this documentation, at /docs
   ```

   Without them, the server's web pages and `/docs` show a placeholder.

4. **Build the server:**

   ```powershell
   cargo build --release -p manthan-server
   ```

   The binary is `target\release\manthan-server.exe`. Copy it to a folder of its own, for
   example `C:\Manthan\`.

5. **Check it runs:**

   ```powershell
   C:\Manthan\manthan-server.exe version
   ```

## Windows differences

- Windows has no Unix sockets, so `server.bind` must be a loopback address such as
  `127.0.0.1:<port>`.
- Put the config at `%ProgramData%\Manthan\manthan.toml`; the service installer expects it there.

## Next

[Run the server for the first time](../first-run/), then [run it as a service](../run-as-service/).
