// OpenAI Node SDK compatibility against a running Manthan Server (1.J).
//
// Run by tests/sdk/run.py, which starts a scratch server with a real model and exports
// MANTHAN_SDK_BASE_URL (".../v1"), MANTHAN_SDK_API_KEY, MANTHAN_SDK_MODEL and, when an embedding
// model is configured, MANTHAN_SDK_EMBED_MODEL. Without them every test is skipped.

import { test } from 'node:test';
import assert from 'node:assert/strict';

const { MANTHAN_SDK_BASE_URL: baseURL, MANTHAN_SDK_API_KEY: apiKey } = process.env;
const MODEL = process.env.MANTHAN_SDK_MODEL;
const EMBED_MODEL = process.env.MANTHAN_SDK_EMBED_MODEL;

let OpenAI = null;
try {
  ({ default: OpenAI } = await import('openai'));
} catch {
  OpenAI = null;
}

const skip = !OpenAI
  ? 'the openai package is not installed (run `just sdk-setup`)'
  : !(baseURL && apiKey && MODEL)
    ? 'no server: run through `just sdk-test` (MANTHAN_SDK_* not set)'
    : false;

const client = skip ? null : new OpenAI({ baseURL, apiKey, maxRetries: 0, timeout: 120_000 });

const weatherTool = {
  type: 'function',
  function: {
    name: 'get_weather',
    description: 'Current weather for a city.',
    parameters: { type: 'object', properties: { city: { type: 'string' } }, required: ['city'] },
  },
};

test('models list and retrieve', { skip }, async () => {
  const ids = [];
  for await (const m of client.models.list()) ids.push(m.id);
  assert.ok(ids.includes(MODEL), ids.join(','));
  const model = await client.models.retrieve(MODEL);
  assert.equal(model.id, MODEL);
});

test('chat, non-streaming', { skip }, async () => {
  const r = await client.chat.completions.create({
    model: MODEL,
    messages: [
      { role: 'system', content: 'Answer in one word.' },
      { role: 'user', content: 'What colour is grass?' },
    ],
    max_tokens: 64,
    temperature: 0,
  });
  assert.equal(r.object, 'chat.completion');
  assert.equal(r.model, MODEL);
  assert.ok(r.choices[0].message.content, JSON.stringify(r));
  assert.ok(['stop', 'length'].includes(r.choices[0].finish_reason));
  assert.ok(r.usage.completion_tokens > 0);
});

test('chat, streaming with usage', { skip }, async () => {
  const stream = await client.chat.completions.create({
    model: MODEL,
    messages: [{ role: 'user', content: 'Count from 1 to 5.' }],
    max_tokens: 48,
    stream: true,
    stream_options: { include_usage: true },
  });
  let text = '';
  let finish = null;
  let usage = null;
  let chunks = 0;
  for await (const chunk of stream) {
    chunks += 1;
    assert.equal(chunk.object, 'chat.completion.chunk');
    if (chunk.usage) usage = chunk.usage;
    for (const c of chunk.choices) {
      text += c.delta?.content ?? '';
      finish = c.finish_reason ?? finish;
    }
  }
  assert.ok(chunks > 2);
  assert.ok(text.trim().length > 0, 'no streamed text');
  assert.ok(['stop', 'length'].includes(finish));
  assert.ok(usage && usage.completion_tokens > 0, 'final usage chunk');
});

test('chat, streaming helper and abort', { skip }, async () => {
  const runner = client.chat.completions.stream({
    model: MODEL,
    messages: [{ role: 'user', content: 'Write a long story about a ship.' }],
    max_tokens: 256,
  });
  let deltas = 0;
  for await (const chunk of runner) {
    if (chunk.choices[0]?.delta?.content) deltas += 1;
    if (deltas >= 3) {
      runner.abort();
      break;
    }
  }
  assert.ok(deltas >= 3);
});

test('tool call, non-streaming and streaming', { skip }, async () => {
  const r = await client.chat.completions.create({
    model: MODEL,
    messages: [{ role: 'user', content: 'What is the weather in Paris? Use the tool.' }],
    tools: [weatherTool],
    tool_choice: 'required',
    max_tokens: 128,
    temperature: 0,
  });
  const calls = r.choices[0].message.tool_calls;
  assert.ok(calls && calls.length > 0, JSON.stringify(r.choices[0]));
  assert.equal(calls[0].function.name, 'get_weather');
  assert.equal(typeof calls[0].function.arguments, 'string');
  assert.equal(r.choices[0].finish_reason, 'tool_calls');

  const stream = await client.chat.completions.create({
    model: MODEL,
    messages: [{ role: 'user', content: 'Weather in Berlin? Use the tool.' }],
    tools: [weatherTool],
    tool_choice: 'required',
    max_tokens: 128,
    stream: true,
  });
  let name = '';
  let finish = null;
  for await (const chunk of stream) {
    for (const c of chunk.choices) {
      for (const call of c.delta?.tool_calls ?? []) name += call.function?.name ?? '';
      finish = c.finish_reason ?? finish;
    }
  }
  assert.equal(name, 'get_weather');
  assert.equal(finish, 'tool_calls');
});

test('embeddings (base64 by default in the Node SDK)', { skip: skip || (!EMBED_MODEL && 'no embedding model configured') }, async () => {
  const r = await client.embeddings.create({ model: EMBED_MODEL, input: ['hello', 'world'] });
  assert.equal(r.data.length, 2);
  assert.ok(r.data[0].embedding.length > 8);
  assert.ok(Number.isFinite(r.data[0].embedding[0]));
});

test('errors map to SDK exceptions', { skip }, async () => {
  await assert.rejects(
    client.chat.completions.create({ model: 'no-such-model', messages: [{ role: 'user', content: 'x' }] }),
    (e) => e instanceof OpenAI.NotFoundError && e.code === 'model_not_found',
  );
  const bad = new OpenAI({ baseURL, apiKey: 'mk_live_wrong', maxRetries: 0 });
  await assert.rejects(bad.models.list(), (e) => e instanceof OpenAI.AuthenticationError);
});
