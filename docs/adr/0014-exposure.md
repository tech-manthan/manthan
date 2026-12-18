# ADR-0014: Public exposure: Tailscale Funnel by default, provider switchable in config

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §9.2, §12.1)

## Context

The server runs on a MacBook Air behind a home router; testers outside the house must reach it
over HTTPS (ARCHITECTURE-PLAN §9). There is no owned domain yet, and the user wants a free option
now and their own domain later by changing config only (§12, §12.1). Router port forwarding is
ruled out (§9.2). SSE streaming must pass through the tunnel without buffering (§9.4).

## Decision

- **Default provider: Tailscale Funnel**, giving a stable `https://<machine>.<tailnet>.ts.net`
  name with TLS terminated by `tailscaled` on the Mac, forwarding to Manthan on loopback.
- `[exposure] provider = "none" | "tailscale-funnel" | "cloudflare-tunnel" | "reverse-proxy"`,
  plus `public_url` and `extra_origins`. **No domain, hostname or port is hard-coded**; all derived
  URLs (OAuth redirects, e-mail links, CORS, cookie domain, passkey RP ID) come from `public_url`.
- Manthan **binds `127.0.0.1`** when a tunnel provider is selected (bind address from config);
  inference sidecars always bind `127.0.0.1` (ADR-0004).
- Manthan does not start or configure the tunnel itself in Phase 1. `deploy/macos/` holds the
  launchd and tunnel configs; `manthan doctor` checks that `public_url` resolves, TLS is valid,
  and an SSE request streams end to end (§12.1).
- **Turning exposure on is an outward-facing action: it needs the user's explicit approval**
  (CLAUDE.md), and only after login, API keys, low per-key limits, `max_tokens` caps and body size
  limits are on (§9.4).
- Switching later to Cloudflare Tunnel on an own domain = change `provider` and `public_url`.
  Known costs (§12.1): passkeys must be re-registered (RP ID changes) and OAuth apps need the new
  redirect URIs, which `manthan doctor` prints.

## Consequences

- Free, no domain, no router changes, stable URL across restarts (unlike Cloudflare quick tunnels).
- Funnel constraints: only certain public ports are allowed (443, 8443, 10000 per Tailscale docs),
  HTTPS certificates and Funnel must be enabled in the tailnet policy, and bandwidth is limited;
  fine for 2–4 testers.
- The `*.ts.net` name reveals the tailnet name; acceptable for testing.
- No DDoS shield or edge access control like Cloudflare Access; rate limits and auth in Manthan
  carry the load. `/admin` and `/metrics` exposure must be decided explicitly (threat model).

## Alternatives considered

- **Cloudflare Tunnel:** recommended in §9.2 for an own domain (TLS, DDoS protection, Access), but
  needs a domain on Cloudflare DNS; kept as the switchable second provider.
- **Cloudflare quick tunnel:** free, no domain, but the URL changes on every restart.
- **Tailscale private (no Funnel):** safest, only for invited devices; a valid `provider = "none"`
  setup for private testing.
- **ngrok:** limited free tier, random URLs.
- **Port forwarding / public IP:** exposes the Mac directly and fails behind CGNAT. Rejected.
