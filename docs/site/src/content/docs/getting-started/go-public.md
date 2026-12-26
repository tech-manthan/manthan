---
title: Go public
description: Make Manthan Server reachable from the internet over HTTPS with Tailscale Funnel or Cloudflare Tunnel, and set public_url.
sidebar:
  order: 9
---

By the end of this page your server will answer at an `https://` address that people outside
your machine can use, and `exposure.public_url` will hold that address. Manthan never opens a
port on your router: an outbound tunnel carries the traffic, and TLS is handled by the tunnel.

:::caution[This exposes your server to the internet]
Go ahead only when all of this holds:

- `doctor` shows no `[FAIL]` lines.
- Sign-up is `invite_only` (the default) or `closed`.
- Every client uses an API key, and the plans' limits are low enough for strangers to find.
- `max_tokens` and request size are capped (the flags `limits.max_output_tokens` and
  `limits.max_request_bytes`, plus the plans).

Both expose scripts are **dry runs** unless you pass the explicit flag shown below, and they
print this checklist.
:::

## Pick a tunnel

| | Tailscale Funnel | Cloudflare Tunnel |
|---|---|---|
| Domain | none needed: you get `https://<machine>.<tailnet>.ts.net` | your own domain on Cloudflare |
| Where TLS ends | on your machine | at Cloudflare's edge: Cloudflare sees prompts, replies, passwords and keys in plain text |
| `exposure.provider` | `tailscale-funnel` | `cloudflare-tunnel` |

Tailscale Funnel is the default choice.

## Listen on a Unix socket (macOS and Linux)

The tunnel client tells the server each visitor's IP address in a header. The server believes
that header only when it can tell the tunnel apart from other programs on the machine. On macOS
and Linux, use a Unix socket:

```toml
[server]
bind = "unix:data/run/manthan.sock"
```

The socket is created owner-only; the tunnel daemon can still open it. With a TCP bind and a
tunnel, `serve` refuses to start unless something adds the proxy secret
(`server.proxy_secret_file`) or you set `server.trust_loopback_proxy = true`, which lets any local
program set its own client IP (the server logs a warning). On Windows there are no Unix sockets,
so those are the two choices there.

## Tailscale Funnel

1. Install Tailscale and run `tailscale up`. In the tailnet admin console, enable MagicDNS,
   HTTPS certificates and Funnel for this machine.
2. Dry run, then enable:

   ```bash
   scripts/expose-tailscale.sh --config <config>
   scripts/expose-tailscale.sh --config <config> --yes-expose-publicly
   ```

   On Windows:

   ```powershell
   scripts\expose-tailscale.ps1 -Config <config>
   scripts\expose-tailscale.ps1 -Config <config> -ExposePublicly yes-expose-publicly
   ```

   The script reads `server.bind` from your config and accepts only a Unix socket or a loopback
   address.
3. Put the `[exposure]` block it prints into your config. It looks like this, with your own
   address:

   ```toml
   [exposure]
   provider = "tailscale-funnel"
   public_url = "https://<machine>.<tailnet>.ts.net"
   ```

4. Restart the server and run `manthan-server --config <config> doctor` (without `--offline`).
   The `exposure` and `public-url` checks must pass.

Funnel stays on across reboots until you turn it off:
`scripts/expose-tailscale.sh --config <config> --off --apply` (`-Off -Apply` on Windows).

## Cloudflare Tunnel

1. Install `cloudflared`. As the user that runs the server (not root), run
   `cloudflared tunnel login` and pick your domain.
2. Dry run, then create and run the tunnel:

   ```bash
   scripts/expose-cloudflare.sh --hostname <name.your-domain> --config <config>
   scripts/expose-cloudflare.sh --hostname <name.your-domain> --config <config> --yes-expose-publicly
   ```

   (`scripts\expose-cloudflare.ps1 -Hostname ... -ExposePublicly yes-expose-publicly` on Windows.)
3. Set `provider = "cloudflare-tunnel"` and `public_url = "https://<name.your-domain>"`, restart
   and run `doctor`.

To keep the tunnel running after you log out, run `cloudflared tunnel --config <dir>/manthan.yml
run <name>` under your OS service manager as the server's user. More detail, including Linux and
Windows specifics, is in `docs/ops/hosting.md` in the source repository.

## Rules for `public_url`

- No path and no trailing slash: `https://your-server.example`, not `https://your-server.example/`.
- With a tunnel it must be `https`. Plain `http` is allowed only for a loopback host.
- With a Unix socket bind it must be set.
- Email links, invite links, the device-login page, allowed browser origins and token issuers
  are all built from it, so set it before you send invites.

## Also do this once you are public

- Use an address on your own domain: [Use your own domain for the server](../own-domain/).
- Switch mail from `log` to SMTP so people get their links:
  [Send email from your own domain](../../admin/own-domain-email/).
- Consider a CAPTCHA on sign-up and login: [Sign-in and security](../../admin/sign-in/).
- Before you open sign-up to the public, set up alerts and an outside check:
  [Monitoring and alerts](../../admin/monitoring/).
