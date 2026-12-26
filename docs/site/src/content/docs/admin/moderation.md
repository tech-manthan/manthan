---
title: Moderation
description: Check prompts with a moderation endpoint before they reach a model, and set up a self-hosted one.
sidebar:
  order: 8
---

With the moderation hook on, Manthan Server sends the newest user message of every chat request to
a moderation endpoint **before** a model sees it. A flagged prompt is refused and recorded; the
model is never asked.

It is **off by default**. You need a moderation endpoint that speaks the OpenAI
`/v1/moderations` format. This page shows how to set one up on your own machine.

## What is checked

- `POST /v1/chat/completions`, `/v1/responses` and `/v1/messages` (when those APIs are on), and
  messages sent in the web chat.
- Only the newest turn: the user messages after the last answer. Earlier turns were checked when
  they were sent. Very long texts are cut to their first and last parts (32,000 characters in all).
- The check runs after the plan's limits and before the request is queued for a model. In the web
  chat, a flagged message is not stored.

## What people see

| Case | Answer |
|---|---|
| Flagged | `400 content_flagged` ("The message was flagged by the content check and not sent to the model.") |
| The endpoint is not set up, cannot be reached, is slower than `timeout`, or answers an error | `503 moderation_unavailable` with `Retry-After: 5`, unless `abuse.moderation.fail_open` is on |

With `abuse.moderation.fail_open` on, a failed check lets the prompt through and logs a warning.
Choose it if keeping the service up matters more than the check. The default is to refuse
("fail closed").

## What is recorded

- The usage log counts the refused request with the code `content_flagged`.
- The audit log gets `moderation.flagged` for the person, with the flagged **categories only**.
  The text of the prompt is never stored.
- The metric `manthan_moderation_checks_total{result}` counts `clean`, `flagged` and
  `unavailable` checks. Alert on a rise in `unavailable`.

## Set up

### 1. Run a moderation endpoint

Any server that takes `POST /v1/moderations` works:

```json
{"input": ["text one", "text two"], "model": "optional-name"}
```

and answers:

```json
{"results": [{"flagged": false, "categories": {"violence": false}}]}
```

A prompt counts as flagged when any result has `"flagged": true`. The categories that are `true`
go to the audit log.

**A hosted one**: the OpenAI moderation endpoint has this format. Your users' prompts then leave
your server: say so in your privacy notice.

**A self-hosted one**: llama.cpp serves chat, not `/v1/moderations`, so run a small *guard model*
(a model trained to classify prompts as safe or unsafe) behind a short adapter:

1. Pick a guard model and **check its licence first** (see [Model licences](../model-licences/)).
   Some guard models have permissive licences, others carry use restrictions.
2. Run it with its own llama-server, on another port than your chat models, for example:

   ```bash
   llama-server -m models/<guard-model>.gguf --host 127.0.0.1 --port 8091 -c 4096
   ```

3. Run an adapter that turns `/v1/moderations` into a chat call to the guard model. This one
   uses only the Python standard library; adjust `PROMPT` and `is_unsafe` to what your guard
   model answers (read its model card):

   ```python
   # moderation_adapter.py: POST /v1/moderations -> a guard model on llama-server.
   import json, urllib.request
   from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

   GUARD = "http://127.0.0.1:8091/v1/chat/completions"

   def is_unsafe(text):
       body = json.dumps({"messages": [{"role": "user", "content": text}],
                          "max_tokens": 16, "temperature": 0}).encode()
       req = urllib.request.Request(GUARD, body, {"content-type": "application/json"})
       with urllib.request.urlopen(req, timeout=10) as r:
           answer = json.load(r)["choices"][0]["message"]["content"]
       return "unsafe" in answer.lower()

   class Handler(BaseHTTPRequestHandler):
       def do_POST(self):
           data = json.loads(self.rfile.read(int(self.headers["content-length"])))
           texts = data["input"] if isinstance(data["input"], list) else [data["input"]]
           results = [{"flagged": f, "categories": {"unsafe": f}} for f in map(is_unsafe, texts)]
           out = json.dumps({"results": results}).encode()
           self.send_response(200)
           self.send_header("content-type", "application/json")
           self.end_headers()
           self.wfile.write(out)

   ThreadingHTTPServer(("127.0.0.1", 8090), Handler).serve_forever()
   ```

   ```bash
   python3 moderation_adapter.py
   ```

Keep both on `127.0.0.1`: they need no key and must not be reachable from outside.

### 2. Point Manthan Server at it

In your config file:

```toml
[abuse.moderation]
url = "http://127.0.0.1:8090/v1/moderations"
timeout = "3s"
# model = "omni-moderation-latest"      # sent as "model"; leave out if your endpoint ignores it
# api_key_env = "MODERATION_API_KEY"    # only for an endpoint that needs a key
```

For a hosted endpoint that needs a key, put the key in the environment variable you name in
`api_key_env` (never in the config file). It is sent as `Authorization: Bearer`. The server does
not follow redirects from the endpoint. Restart the server after changing the config;
`manthan-server --config <config> config check` warns when the key variable is not set.

All settings: [Settings](../../reference/settings/) (section `[abuse.moderation]`).

### 3. Turn it on

```bash
manthan-server --config <config> flags set abuse.moderation.enabled true --note "moderation on"
# optional: let prompts through when the check fails
manthan-server --config <config> flags set abuse.moderation.fail_open true
```

### 4. Check that it works

Send a prompt your guard model flags:

```bash
curl -s "$MANTHAN_URL/v1/chat/completions" -H "Authorization: Bearer $MANTHAN_API_KEY" \
  -H 'content-type: application/json' \
  -d '{"model":"<model>","messages":[{"role":"user","content":"<a prompt that should be flagged>"}]}'
```

The answer is `400` with `"code": "content_flagged"`, the console's **Usage and audit** shows a
`moderation.flagged` event, and `manthan_moderation_checks_total{result="flagged"}` went up. Stop
the adapter and send any prompt: you get `503 moderation_unavailable` (or, with `fail_open`, an
answer and a warning in the server log).

Each check adds the endpoint's time to every chat request. A small guard model on the same Mac
takes a share of its memory and GPU; on a 16 GB machine choose one of about 1–2 B parameters.

See also [Abuse reports](../abuse-reports/).
