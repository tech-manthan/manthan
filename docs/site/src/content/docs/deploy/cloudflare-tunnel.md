---
title: Cloudflare Tunnel
description: Reach a Manthan Server in Docker Compose or Kubernetes from the internet through a Cloudflare Tunnel, without a public address or open ports - setting up the Cloudflare account, the tunnel and its token.
sidebar:
  order: 5
---

A Cloudflare Tunnel lets people reach the server at your domain while the machine has no public
address and no open ports: the `cloudflared` connector opens an outgoing connection to
Cloudflare, and Cloudflare sends the requests through it. TLS ends at Cloudflare's edge.

Making the server public is the owner's decision. Before you start, check the list on
[Make it public](../../getting-started/go-public/).

## What you need

- A Cloudflare account (the free plan is enough).
- A domain whose DNS is managed by Cloudflare. A domain bought elsewhere works: in Cloudflare
  add it as a site and change its name servers at your registrar to the two Cloudflare shows.
- The server running with [Docker Compose](../compose/) or [Helm](../kubernetes/).

## Step 1: create the tunnel

1. Sign in to the Cloudflare dashboard and open **Zero Trust**. The first time it asks for a team
   name and a plan: choose the **Free** plan.
2. Go to **Networks → Tunnels** and choose **Create a tunnel**.
3. Choose **Cloudflared** as the connector type, give the tunnel a name (for example
   `manthan`), and save.
4. The next page shows install commands with a long token after `--token`. Copy only the token
   (it starts with `eyJ`). Do not run the commands: the container does that. **The token is a
   secret**: anyone who has it can run your tunnel.

## Step 2: give the token to the connector

### Docker Compose

```bash
cd deploy/compose
printf '%s' '<the token>' > secrets/cloudflare_tunnel_token
```

In `.env` set:

```bash
MANTHAN_PUBLIC_URL=https://llm.example.com      # the hostname of Step 3
MANTHAN_SITE_ADDRESS=:80                         # Caddy needs no certificate of its own
MANTHAN_CLIENT_IP_HEADER=cf-connecting-ip        # the client address comes from Cloudflare
MANTHAN_PUBLISH_ADDRESS=127.0.0.1                # keep the direct ports on this machine
```

and start with the extra profile:

```bash
docker compose --profile cpu --profile tunnel up -d
```

### Kubernetes

```bash
kubectl -n <ns> create secret generic cloudflare-tunnel --from-literal=token='<the token>'
```

```yaml
config:
  publicUrl: https://llm.example.com
  clientIpHeader: cf-connecting-ip
cloudflared:
  enabled: true
  tokenSecret: { name: cloudflare-tunnel, key: token }
ingress:
  enabled: false
networkPolicy:
  enabled: true            # so only cloudflared reaches the gateway's public port
```

`helm upgrade --install …` as on [Kubernetes (Helm)](../kubernetes/). Two connector replicas
run by default, so a node going away does not cut the tunnel.

Back in the Cloudflare dashboard the tunnel shows **Healthy** once the connector is up.

## Step 3: the public hostname

In the tunnel, open **Public Hostname** (or **Published application routes**) and add one:

| Field | Docker Compose | Kubernetes |
|---|---|---|
| Subdomain and domain | for example `llm` and `example.com` | the same |
| Service type | `HTTP` | `HTTP` |
| URL | `caddy:8081` (`MANTHAN_TUNNEL_LISTEN_PORT`) | `<release>-manthan.<ns>.svc.cluster.local:8080` (the gateway Service and `gateway.port`; with a release named `manthan` the Service is `manthan`) |

Under **Additional application settings → HTTP Settings** leave **Disable Chunked Encoding**
off: streamed answers need it. Cloudflare creates the DNS record itself.

Open `https://llm.example.com/healthz`: it answers `{"status":"ok"}`. Then sign in at the public
URL.

## Why the client address is right

Cloudflare sets `CF-Connecting-IP` to the visitor's address; a visitor cannot choose it. With
`cf-connecting-ip` the server reads the address from that header, but only on requests that carry
the proxy secret, which Caddy adds. The direct listener Caddy publishes on the host removes any
`CF-Connecting-IP` a client sends, so it cannot be faked by going around the tunnel. In
Kubernetes, the network policy lets only the cloudflared pods reach the public port.

## Streaming and limits

Cloudflare's free plan ends a request that sends nothing for 100 seconds, and limits uploads to
100 MB. Streams send tokens continuously and are not affected; a very slow model that thinks
for longer than that before its first token may be. Keep `server.body_read_timeout` and upload
limits below Cloudflare's.

## Turning it off

Compose: `docker compose stop cloudflared` (or start without `--profile tunnel`). Kubernetes:
`cloudflared.enabled: false`. To end it for good, delete the tunnel in the Cloudflare dashboard,
which also makes the token useless.
