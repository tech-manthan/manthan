---
title: Use your own domain for the server
description: Give Manthan Server an address like https://ai.example.com with Tailscale Funnel, Cloudflare Tunnel or a reverse proxy with TLS, and set public_url.
sidebar:
  order: 10
---

By default the server is reached at whatever address its tunnel gives it. This page shows how to
use an address on your own domain instead, for example `https://ai.example.com`, and why
`exposure.public_url` must always match it. Read [Go public](../go-public/) first: the safety
checklist there applies here too.

Replace `example.com` and `ai.example.com` with your own names.

## Why `public_url` matters

`exposure.public_url` is the one place the server's external address is set. Everything people
click is built from it:

- links in emails (address confirmation, password reset, invites);
- the device-login page that the CLI opens;
- the allowed browser origins (CORS) and the issuer of sign-in tokens;
- the host check: requests for another host name are refused with `421 misdirected_request`.

So when the address changes, change `public_url` and restart. Links sent before the change point
to the old address.

## Choose how to reach the server

| | Tailscale Funnel | Cloudflare Tunnel | Reverse proxy with TLS |
|---|---|---|---|
| Your own domain | no: `https://<machine>.<tailnet>.ts.net` | yes, on Cloudflare DNS | yes, any DNS host |
| Open ports on your router | none | none | `443` (and `80` for certificates) |
| Where TLS ends | your machine | Cloudflare's edge (Cloudflare can read the traffic) | your machine |
| `exposure.provider` | `tailscale-funnel` | `cloudflare-tunnel` | `reverse-proxy` |

Tailscale Funnel is today's default setup and needs no domain; it cannot use your own domain
name. For your own name, pick Cloudflare Tunnel (no open ports) or a reverse proxy on a machine
with a public IP address (a small cloud server, or a home connection with port forwarding).

## Cloudflare Tunnel

1. Add `example.com` to Cloudflare (it becomes the domain's DNS host).
2. Follow [Go public → Cloudflare Tunnel](../go-public/#cloudflare-tunnel) with
   `--hostname ai.example.com`. The script creates the tunnel and its DNS record (a `CNAME` from
   `ai.example.com` to the tunnel).
3. Set:

   ```toml
   [exposure]
   provider = "cloudflare-tunnel"
   public_url = "https://ai.example.com"
   ```

4. Restart and run `manthan-server --config <config> doctor` (without `--offline`).

## Reverse proxy with TLS (Caddy or nginx)

### The DNS record

At your DNS host, point the name at the machine that runs the proxy:

```text
ai.example.com.  A      203.0.113.10        ; the machine's public IPv4 address
ai.example.com.  AAAA   2001:db8::10        ; optional, its IPv6 address
```

Or, if the machine already has a name, `ai.example.com. CNAME host.example.net.` instead.
Check it with `dig +short ai.example.com` (macOS, Linux) or
`Resolve-DnsName ai.example.com` (Windows).

### Manthan behind the proxy

The server keeps listening on loopback; only the proxy faces the internet. It believes the
client IP header only from a proxy that proves itself, so give the proxy a shared secret:

```toml
[server]
bind = "127.0.0.1:8080"
proxy_secret_file = "data/proxy-secret"   # one random line, owner-only

[exposure]
provider = "reverse-proxy"
public_url = "https://ai.example.com"
```

Create the secret once, for example with `openssl rand -hex 32 > data/proxy-secret`, and give the
same value to the proxy in its `x-manthan-proxy-secret` header.

### Caddy

Caddy gets and renews the TLS certificate by itself:

```text
ai.example.com {
	reverse_proxy 127.0.0.1:8080 {
		header_up X-Manthan-Proxy-Secret {env.MANTHAN_PROXY_SECRET}
		flush_interval -1
	}
}
```

Start Caddy with `MANTHAN_PROXY_SECRET` set to the secret. `flush_interval -1` passes streamed
answers through at once.

### nginx

With a certificate from your usual ACME client (for example certbot):

```text
server {
    listen 443 ssl;
    http2 on;
    server_name ai.example.com;
    ssl_certificate     /etc/letsencrypt/live/ai.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/ai.example.com/privkey.pem;

    client_max_body_size 20m;
    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Manthan-Proxy-Secret "<the secret>";
        proxy_buffering off;          # streamed answers
        proxy_read_timeout 600s;      # long generations
    }
}
```

Keep the nginx file readable only by root, since it holds the secret.

Restart the server and run `doctor` without `--offline`: the `public-url` check opens
`https://ai.example.com/healthz` through the proxy.

## After the address works

- Send mail from the same domain: [Send email from your own domain](../../admin/own-domain-email/).
- Links in mails and invites now use the new address; ask people to use new invite links.
