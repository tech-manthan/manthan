---
title: Manthan documentation
description: Run open-weight language models on your own hardware and share them with your team through an OpenAI-compatible API.
---

Manthan lets you run open-weight language models on a machine you control and use them from any
tool that speaks the OpenAI API. It has two parts:

- **Manthan Server** (`manthan-server`): a self-hosted gateway in front of
  [llama.cpp](https://github.com/ggml-org/llama.cpp)'s `llama-server`. It adds accounts, invites,
  API keys, per-plan quotas, several models with load-on-demand, usage records, an audit log, a
  web admin console, and runtime feature flags. Clients talk to it at `/v1/...` exactly as they
  would talk to OpenAI.
- **Manthan CLI** (`manthan`): a coding agent for the terminal that uses Manthan Server (or
  another provider) as its model. It is being built now; see [the CLI section](cli/) for what
  works today.

## Who it is for

- **Company admins** who want private AI for a team: the models and every prompt stay on your
  hardware, people join by invite, and each person gets their own API keys and limits.
- **Solo developers** who want a local model behind a proper API, with keys, quotas and a web
  console, reachable from a laptop or from anywhere through a tunnel.

## What you need

- A machine to run the server: macOS (Apple silicon), Linux or Windows.
- Enough memory for the model you pick. As a guide, a 4–8B model in 4-bit quantisation fits on a
  16 GB machine.
- A Rust toolchain to build Manthan. There are no prebuilt release binaries yet.

## Where to go next

1. [Install Manthan Server](getting-started/install-macos/) (or on
   [Linux](getting-started/install-linux/) or [Windows](getting-started/install-windows/)).
2. [Run it for the first time](getting-started/first-run/).
3. [Add your first model](getting-started/add-a-model/).
4. [Create the first admin and sign in](getting-started/first-admin/).
5. [Make an API key](getting-started/first-api-key/) and [connect a client](connect/).
6. When it works locally, [make it reachable from the internet](getting-started/go-public/).

Already running? Go to [Administration](admin/) to manage people, models and limits, or to
[Troubleshooting](troubleshooting/) if something is wrong.
