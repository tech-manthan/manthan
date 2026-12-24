---
title: JavaScript and TypeScript (OpenAI SDK)
description: Use Manthan Server from Node.js with the official openai package.
sidebar:
  order: 3
---

By the end of this page you will call your Manthan models from Node.js (or Deno or Bun) with the
official `openai` package.

## Set up

```bash title="macOS and Linux"
npm install openai
export MANTHAN_BASE_URL="https://your-server.example/v1"   # {public_url}/v1
export MANTHAN_API_KEY="mk_live_..."
```

```powershell title="Windows (PowerShell)"
npm install openai
$env:MANTHAN_BASE_URL = "https://your-server.example/v1"   # {public_url}/v1
$env:MANTHAN_API_KEY = "mk_live_..."
```

## Chat

```ts
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: process.env.MANTHAN_BASE_URL,
  apiKey: process.env.MANTHAN_API_KEY,
});

const reply = await client.chat.completions.create({
  model: "my-model", // example: a name from client.models.list()
  messages: [{ role: "user", content: "Write a haiku about rivers." }],
  max_tokens: 200,
});
console.log(reply.choices[0].message.content);
```

## Stream

```ts
const stream = await client.chat.completions.create({
  model: "my-model",
  messages: [{ role: "user", content: "Count to five." }],
  stream: true,
});
for await (const chunk of stream) {
  process.stdout.write(chunk.choices[0]?.delta?.content ?? "");
}
```

## In the browser

Do not put an API key in a web page: anyone can read it. Call Manthan from your own backend
instead. If a web app on another origin must call the server directly (for example during
development), the admin adds that origin to `exposure.extra_origins` in the config; otherwise
the browser blocks the request (CORS).
