---
title: Install on Linux
description: Build Manthan Server and install a llama-server build for your GPU on Linux.
sidebar:
  order: 2
---

By the end of this page you will have a `manthan-server` binary and a `llama-server` build that
uses your GPU (or the CPU). There are no prebuilt Manthan releases or distribution packages yet,
so you build Manthan from source.

:::note
The Linux service installer has been checked by dry runs and linting only, not yet on real
hardware.
:::

## Which GPU is used

Manthan does not choose the GPU. The `llama-server` build you install and point the config at
decides it:

| Hardware | llama-server build |
|---|---|
| NVIDIA | CUDA (the driver must be installed and `nvidia-smi` must work) |
| AMD or Intel | Vulkan, or ROCm for AMD |
| No usable GPU | CPU |

## Steps

1. **Install Rust** with [rustup](https://rustup.rs). When you build in the repository, rustup
   reads `rust-toolchain.toml` and installs the pinned compiler version.

2. **Install llama-server.** Download the build for your hardware from the llama.cpp GitHub
   releases page, or use your distribution's package. Check it:

   ```bash
   llama-server --version
   llama-server --list-devices
   ```

   Note its full path: you will put it in the config as `backends.llama_server.binary`. If the
   CUDA libraries need environment variables (for example `CUDA_VISIBLE_DEVICES`), list their
   names in `backends.llama_server.env_passthrough`; the server starts `llama-server` with an
   otherwise empty environment.

3. **Build the web console** (optional but recommended). Install Node.js, then from the
   repository root:

   ```bash
   cd web/admin && npm ci --ignore-scripts && npm run build && cd ../..
   cd docs/site && npm ci --ignore-scripts && npm run build && cd ../..   # this documentation, at /docs
   ```

   (`just web` and `just docs` do the same if you have `just`.) Without them, the server's web
   pages and `/docs` show a placeholder.

4. **Build the server:**

   ```bash
   cargo build --release -p manthan-server
   ```

5. **Install the binary** where the service will find it:

   ```bash
   sudo cp target/release/manthan-server /usr/local/bin/
   manthan-server version
   ```

## Next

[Run the server for the first time](../first-run/), then [run it as a service](../run-as-service/).
