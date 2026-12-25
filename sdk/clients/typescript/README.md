# manthan-client (TypeScript / JavaScript)

Client library for Manthan Server: OpenAI-shaped chat, completions, embeddings and models, plus
API keys, account and usage, invites, flags, sign-in and the admin API. Node 22.18+, Deno, Bun
or browsers; no runtime dependencies, no telemetry.

```ts
import { Manthan } from 'manthan-client';

const client = new Manthan({ baseURL: 'https://your-server.example', apiKey: 'mk_live_...' });
const reply = await client.chat.completions.create({
  model: 'main-chat',
  messages: [{ role: 'user', content: 'Hi' }],
});
console.log(reply.choices[0]?.message.content);
```

Guide: the "Client libraries" section of the Manthan documentation (`/docs/clients/typescript/`
on your server). `npm ci && npm run ci` typechecks, tests, builds and checks licences.
`src/generated/` is generated (`just clients-gen`).

Licence: FSL-1.1-ALv2 (`LICENSE.md`).
