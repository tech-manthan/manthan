---
title: Make your first API key
description: Create an API key in the web console and send a first chat request with it.
sidebar:
  order: 8
---

By the end of this page you will have an API key and will have sent a chat request to your own
model. Any OpenAI-compatible client uses the key the same way.

## Create the key

1. Sign in to the web console and open **Your account** (`/ui/account`).
2. Under **API keys**, enter a name (for example the machine or tool it is for).
3. Optionally choose:
   - **Scopes**: `inference` (model routes), `flags:read` (`GET /v1/flags`), `me:read`
     (`GET /v1/me`). All three by default.
   - **Expires in days**: blank uses the server default (flag `auth.api_keys.default_expiry`,
     90 days). The longest allowed is the flag `auth.api_keys.max_expiry` (365 days).
   - **Priority**: `interactive`, `agent` or `batch`, up to what your plan allows.
4. Create it. If you signed in more than 5 minutes ago (flag `auth.session.reauth_window`), the
   form then asks for your current password; enter it and create again.
5. **Copy the key now**: it starts with `mk_live_` and is shown only this once.

The server mails you a notice for every new key. Your email address must be verified to create
keys. Each user may hold up to 10 active keys by default (flag `auth.api_keys.max_per_user`).

Revoke a key from the same page when you no longer need it, or when it may have leaked.

## Send a first request

Replace the address with your server's (`http://127.0.0.1:8080` with the default bind on the
server machine, or your `public_url`), and `my-model` with a model name from the admin console:

```bash title="macOS and Linux"
export MANTHAN_API_KEY="mk_live_..."      # the key you copied

curl https://your-server.example/v1/models \
  -H "Authorization: Bearer $MANTHAN_API_KEY"

curl https://your-server.example/v1/chat/completions \
  -H "Authorization: Bearer $MANTHAN_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "my-model", "messages": [{"role": "user", "content": "Say hello."}]}'
```

```powershell title="Windows (PowerShell)"
$env:MANTHAN_API_KEY = "mk_live_..."      # the key you copied
$headers = @{ Authorization = "Bearer $env:MANTHAN_API_KEY" }

Invoke-RestMethod https://your-server.example/v1/models -Headers $headers

$body = @{ model = "my-model"; messages = @(@{ role = "user"; content = "Say hello." }) } | ConvertTo-Json -Depth 5
Invoke-RestMethod https://your-server.example/v1/chat/completions -Method Post `
  -Headers $headers -ContentType "application/json" -Body $body
```

The first request to an `on_demand` model waits while the model loads.

## Next

- Use the key from code or tools: [Connect](../../connect/).
- Check the whole path, including streaming, with `doctor`: put the key in the variable
  `MANTHAN_DOCTOR_API_KEY` and run `manthan-server --config <config> doctor`.
- Make the server reachable from other machines: [Go public](../go-public/).
