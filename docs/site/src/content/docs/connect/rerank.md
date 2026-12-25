---
title: Rerank
description: Score documents against a query with POST /v1/rerank, from curl or the OpenAI SDKs.
sidebar:
  order: 7
---

By the end of this page you will send a query and a list of texts to `POST /v1/rerank` and get
them back best first, with a relevance score each. Rerank is the second step of search: fetch
some candidates fast, then let a reranker model put the best ones on top.

You need a model with the `rerank` capability and the flag `features.rerank` turned on for you.
Your admin sets both up: [Set up a reranker model](../../admin/rerank-models/). The model name
below (`my-reranker`) is an example; `GET /v1/models` lists the names on your server.

## The request

| Field | Required | What it is |
|---|---|---|
| `model` | yes | a model with the `rerank` capability |
| `query` | yes | the question or search text |
| `documents` | yes | 1 to 1000 texts to score |
| `top_n` | no | return only the best `top_n` (default: all) |
| `return_documents` | no | include each text in its result (default `false`) |

The answer has the same shape as Cohere's and Jina's rerank APIs:

```json
{
  "id": "rerank-…",
  "model": "my-reranker",
  "results": [
    {"index": 1, "relevance_score": 0.9997, "document": {"text": "Giant pandas eat mostly bamboo."}},
    {"index": 3, "relevance_score": 0.0059, "document": {"text": "Pandas are bears native to China."}}
  ],
  "usage": {"total_tokens": 339}
}
```

`index` is the position in your `documents`. Scores are only comparable within one request.
`usage.total_tokens` counts against your token quota like prompt tokens.

## curl

```bash title="macOS and Linux"
curl "$MANTHAN_BASE_URL/rerank" \
  -H "Authorization: Bearer $MANTHAN_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "my-reranker",
    "query": "What do giant pandas eat?",
    "documents": [
      "Paris is the capital of France.",
      "Giant pandas eat mostly bamboo.",
      "The stock market fell on Tuesday.",
      "Pandas are bears native to China."
    ],
    "top_n": 2,
    "return_documents": true
  }'
```

```powershell title="Windows (PowerShell)"
$body = @{
  model = "my-reranker"
  query = "What do giant pandas eat?"
  documents = @("Paris is the capital of France.", "Giant pandas eat mostly bamboo.")
  top_n = 1
} | ConvertTo-Json
Invoke-RestMethod -Method Post -Uri "$env:MANTHAN_BASE_URL/rerank" `
  -Headers @{ Authorization = "Bearer $env:MANTHAN_API_KEY" } `
  -ContentType "application/json" -Body $body
```

`MANTHAN_BASE_URL` is `{public_url}/v1`, as in [curl](../curl/).

## Python (OpenAI SDK)

The OpenAI SDK has no rerank method, but its client can post to any path of the server:

```python
import os
from openai import OpenAI

client = OpenAI(base_url=os.environ["MANTHAN_BASE_URL"], api_key=os.environ["MANTHAN_API_KEY"])

answer = client.post(
    "/rerank",
    body={
        "model": "my-reranker",
        "query": "What do giant pandas eat?",
        "documents": ["Paris is the capital of France.", "Giant pandas eat mostly bamboo."],
    },
    cast_to=object,  # the plain JSON answer
)
for result in answer["results"]:
    print(result["index"], round(result["relevance_score"], 4))
```

## JavaScript (OpenAI SDK)

```js
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: process.env.MANTHAN_BASE_URL,
  apiKey: process.env.MANTHAN_API_KEY,
});

const answer = await client.post("/rerank", {
  body: {
    model: "my-reranker",
    query: "What do giant pandas eat?",
    documents: ["Paris is the capital of France.", "Giant pandas eat mostly bamboo."],
  },
});
console.log(answer.results);
```

## Errors

| Status | Code | Why |
|---|---|---|
| 403 | `feature_disabled` (`param` `features.rerank`) | rerank is off for you |
| 400 | `invalid_body` | empty `query`, no or more than 1000 `documents`, `top_n` of 0 |
| 400 | `unsupported_parameter` (`param` `model`) | the model is not a reranker |
| 413 | `request_too_large` | the body is over `limits.max_request_bytes` |
