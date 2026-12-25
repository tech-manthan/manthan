---
title: TypeScript and JavaScript
description: Install and use the Manthan client library for TypeScript and JavaScript.
sidebar:
  order: 3
---

By the end of this page you will call your Manthan models, and your server's own API, from
TypeScript or JavaScript with the `manthan-client` package. It runs on Node 22.18 or newer, Deno,
Bun and in browsers, and has no runtime dependencies (it uses `fetch`).

## Install from source

The package is not on npm yet. Build it from a copy of the Manthan source and add it to your
project:

```bash
cd path/to/manthan/sdk/clients/typescript
npm ci && npm run build
cd your-project
npm install path/to/manthan/sdk/clients/typescript
```

Then give it your server's address and an API key, as options or in the environment:

```bash
export MANTHANSDK_BASE_URL="https://your-server.example"   # your public_url
export MANTHANSDK_API_KEY="mk_live_..."
```

## Chat

```ts
import { Manthan } from 'manthan-client';

const client = new Manthan(); // or new Manthan({ baseURL: 'https://your-server.example', apiKey: 'mk_live_...' })

const reply = await client.chat.completions.create({
  model: 'main-chat',
  messages: [{ role: 'user', content: 'Write a haiku about rivers.' }],
  max_tokens: 100,
});
console.log(reply.choices[0]?.message.content);
```

Every request and response is typed (`ChatCompletionRequest`, `ChatCompletion`, …), generated
from the server's OpenAPI description.

## Streaming

```ts
const stream = await client.chat.completions.create({
  model: 'main-chat',
  messages: [{ role: 'user', content: 'Count to five.' }],
  stream: true,
  stream_options: { include_usage: true },
});
for await (const chunk of stream) {
  process.stdout.write(chunk.choices[0]?.delta.content ?? '');
}
```

`stream.abort()` (or leaving the loop) closes the connection, and the server stops generating.

## Completions, embeddings, models, account

```ts
await client.completions.create({ model: 'main-chat', prompt: 'Once upon a time', max_tokens: 30 });
const vectors = await client.embeddings.create({ model: 'embed', input: ['first', 'second'] });
const models = await client.models.list();
const me = await client.me.retrieve();
console.log(me.plan.tokens_per_day, me.usage_today.total_tokens);
```

## Keys and admin (need a signed-in session)

```ts
const session = new Manthan({ baseURL: 'https://your-server.example' });
await session.auth.login({ email: 'you@example.com', password: '...' });
const key = await session.apiKeys.create({ name: 'laptop' });
console.log(key.key); // shown only once

// With an admin account:
for await (const user of session.paginate<{ email: string }>('/admin/users', { limit: 100 })) {
  console.log(user.email);
}
await session.admin.invites.create({ role: 'member', max_uses: 1 });
await session.admin.flags.setOverride('features.embeddings', { value: false, note: 'maintenance' });
console.log((await session.admin.usage.summary({ group_by: 'model' })).data);
```

`admin` also has `users`, `waitlist`, `models`, `aliases`, `plans`, `flags`, `usage`, `catalog`,
`audit()` and `stats()`.

## Errors

```ts
import { APIError, FeatureDisabledError, NotFoundError, RateLimitError } from 'manthan-client';

try {
  await client.chat.completions.create({ model: 'nope', messages: [{ role: 'user', content: 'hi' }] });
} catch (e) {
  if (e instanceof NotFoundError) console.log(e.code, e.param, e.requestId);
  else if (e instanceof RateLimitError) console.log('retry after', e.retryAfter);
  else if (e instanceof FeatureDisabledError) console.log('switched off by', e.flag);
  else if (e instanceof APIError) console.log(e.status, e.code, e.message);
  else throw e;
}
```

## Options

| Option | Default | What it does |
|---|---|---|
| `baseURL` | `MANTHANSDK_BASE_URL` | The server's address |
| `apiKey` | `MANTHANSDK_API_KEY` | An API key or an access token |
| `timeout` | `600000` | Milliseconds per request; for streams, per wait for more bytes |
| `maxRetries` | `2` | Retries on 429, 5xx (not 501) and connection errors |
| `defaultHeaders` | none | Sent on every request, e.g. `{ 'x-manthan-priority': 'batch' }` |
| `fetch` | global `fetch` | Your own `fetch` (tests, proxies) |

Every method takes per-call options (`headers`, `timeout`, `maxRetries`, `signal`). Any other
route: `client.call('operation_id', { path_param: '...' })` or `client.request('GET', '/path')`.
