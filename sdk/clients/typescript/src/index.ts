// Manthan client library for TypeScript and JavaScript (Node 22.18+, Deno, Bun, browsers).
//
//   import { Manthan } from 'manthan-client';
//   const client = new Manthan({ baseURL: 'https://your-server', apiKey: 'mk_live_…' });
//   const reply = await client.chat.completions.create({ model: 'main-chat', messages: [{ role: 'user', content: 'Hi' }] });

export {
  Manthan,
  ENV_API_KEY,
  ENV_BASE_URL,
  VERSION,
  parseRetryAfter,
  retryDelayMs,
  retryable,
  type ClientOptions,
  type RequestOptions,
} from './client.ts';
export * from './errors.ts';
export { Stream, SseDecoder, type SseEvent } from './streaming.ts';
export type { CallOptions, PageQuery } from './resources/core.ts';
export type { JsonObject, List } from './resources/admin.ts';
export * from './generated/tables.ts';
export type * from './generated/types.ts';
export { Manthan as default } from './client.ts';
