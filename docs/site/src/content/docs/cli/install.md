---
title: Install the CLI
description: Build the manthan binary from source.
sidebar:
  order: 2
---

By the end of this page you will have the `manthan` binary. There are no prebuilt releases yet,
so you build it from the Manthan source repository with a Rust toolchain (see the server install
pages for setting up Rust on [macOS](../../getting-started/install-macos/),
[Linux](../../getting-started/install-linux/) or
[Windows](../../getting-started/install-windows/)).

```bash title="macOS and Linux"
cargo build --release -p manthan-cli
target/release/manthan
```

```powershell title="Windows (PowerShell)"
cargo build --release -p manthan-cli
target\release\manthan.exe
```

Copy `target/release/manthan` (`manthan.exe` on Windows) to a folder on your `PATH`.

:::note[Coming in a later release]
Today the binary prints its version and exits. The commands described in this section arrive
with the CLI release.
:::

The CLI keeps its files in `~/.manthan` (set `MANTHAN_CLI_HOME` to use another folder), created
readable only by you.
