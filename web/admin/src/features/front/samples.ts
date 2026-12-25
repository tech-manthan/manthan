// The code samples of the front page: an OpenAI SDK (or curl) pointed at this server. The base
// URL comes from `GET /public/info` (`public_url` + /v1) and the model from the server's own
// list, so nothing here names a host or a model.

export type Lang = 'python' | 'javascript' | 'curl';

export const LANGS: { id: Lang; label: string }[] = [
  { id: 'python', label: 'Python' },
  { id: 'javascript', label: 'JavaScript' },
  { id: 'curl', label: 'curl' },
];

/** Placeholder for the key: the visitor makes their own after signing in. */
export const KEY_PLACEHOLDER = 'mk_live_...';

/** Shown when the server lists no models (or keeps them private). */
export const MODEL_PLACEHOLDER = 'your-model';

/** JSON string literal for a value from the server, so a name can never break the sample. */
const q = (v: string): string => JSON.stringify(v);

/** The text a visitor copies. */
export function sample(lang: Lang, baseUrl: string, model: string): string {
  switch (lang) {
    case 'python':
      return [
        'from openai import OpenAI',
        '',
        `client = OpenAI(base_url=${q(baseUrl)},`,
        `                api_key=${q(KEY_PLACEHOLDER)})`,
        `r = client.chat.completions.create(model=${q(model)},`,
        '    messages=[{"role": "user", "content": "Hello"}])',
        'print(r.choices[0].message.content)',
      ].join('\n');
    case 'javascript':
      return [
        'import OpenAI from "openai";',
        '',
        `const client = new OpenAI({ baseURL: ${q(baseUrl)},`,
        `                            apiKey: ${q(KEY_PLACEHOLDER)} });`,
        `const r = await client.chat.completions.create({ model: ${q(model)},`,
        '  messages: [{ role: "user", content: "Hello" }] });',
        'console.log(r.choices[0].message.content);',
      ].join('\n');
    case 'curl': {
      // Single-quoted for the shell: a quote in a model name is closed, escaped and reopened.
      const body = JSON.stringify({ model, messages: [{ role: 'user', content: 'Hello' }] }).replace(/'/g, `'\\''`);
      return [
        `curl ${shellWord(`${baseUrl}/chat/completions`)} \\`,
        '  -H "Authorization: Bearer $API_KEY" \\',
        '  -H "Content-Type: application/json" \\',
        `  -d '${body}'`,
      ].join('\n');
    }
  }
}

/** A URL as one shell word: as is when it is plain, else single-quoted. */
function shellWord(v: string): string {
  return /^[A-Za-z0-9._~:/%-]+$/.test(v) ? v : `'${v.replace(/'/g, `'\\''`)}'`;
}

export type Token = { text: string; kind?: 'kw' | 'str' };

const KEYWORDS = new Set(['from', 'import', 'const', 'new', 'await', 'print', 'curl']);

/** Splits a sample into plain text, keywords and strings for colouring (no HTML is built). */
export function highlight(code: string): Token[] {
  const out: Token[] = [];
  const re = /("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')|\b([a-z]+)\b/g;
  let last = 0;
  for (let m = re.exec(code); m; m = re.exec(code)) {
    const word = m[2];
    if (word !== undefined && !KEYWORDS.has(word)) continue;
    if (m.index > last) out.push({ text: code.slice(last, m.index) });
    out.push({ text: m[0], kind: word !== undefined ? 'kw' : 'str' });
    last = m.index + m[0].length;
  }
  if (last < code.length) out.push({ text: code.slice(last) });
  return out;
}

/** The model the samples use: the first ready one, else the first listed, else a placeholder. */
export function sampleModel(models: { id: string; state: string; capabilities: string[] }[] | undefined): string {
  const chat = (models ?? []).filter((m) => m.capabilities.length === 0 || m.capabilities.includes('chat'));
  return (chat.find((m) => m.state === 'ready') ?? chat[0])?.id ?? MODEL_PLACEHOLDER;
}
