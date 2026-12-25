---
title: The manthan CLI
description: Connect the manthan coding agent to your Manthan Server.
sidebar:
  order: 6
---

The `manthan` command-line coding agent signs in to Manthan Server with a browser-approved
device login, so you never paste an API key into it. The server offers the device login
(`POST /auth/device/code`, the approval page at `{public_url}/ui/device`) when the flag
`auth.device_flow.enabled` is on.

How it works:

1. Run `manthan login https://your-server.example` on your computer.
2. It prints a short code and the address `{public_url}/ui/device`; open it in a browser.
3. Sign in there, check the code matches, and approve. Only approve a code you started yourself.
4. The CLI stores its tokens in `~/.manthan/credentials.json` (owner-only), one entry per server.

Sessions made this way cannot create API keys or invites, and cannot use the admin API unless
an admin turns on the flag `auth.device_flow.allow_admin`.

See [The manthan CLI](../../cli/) for the rest of the agent.
