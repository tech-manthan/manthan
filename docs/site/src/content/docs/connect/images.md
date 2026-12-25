---
title: Images in chat
description: Send pictures to a vision model in /v1/chat/completions, as data URLs or, when allowed, as http(s) links.
sidebar:
  order: 10
---

By the end of this page you will ask a vision model about a picture. Images go in a chat
message as `image_url` content parts, the same way as with OpenAI.

You need a model with the `vision` capability; your admin sets one up with
[Set up a vision model](../../admin/vision-models/). A model without it answers
`400 unsupported_content_part` with the message "This model does not take images."
The model name below (`my-vision-model`) is an example.

## Two ways to send an image

- **A data URL** (always): `data:image/png;base64,…` with PNG, JPEG, WebP or GIF. Each image
  may be at most `limits.max_image_bytes` (default 5 MiB) once decoded, and a request may hold
  at most `limits.max_images` (default 4).
- **An http(s) link** (only when your admin turned on the flag `features.vision_remote_urls`):
  the server downloads the picture once and passes it to the model. It refuses links to
  private or local addresses (your own network, the server itself), follows a few redirects and
  checks each one the same way, and checks that the answer really is an image of an allowed
  type and size. With the flag off, links answer `400 unsupported_content_part`.

## curl

```bash title="macOS and Linux"
IMAGE=$(base64 < photo.png | tr -d '\n')
curl "$MANTHAN_BASE_URL/chat/completions" \
  -H "Authorization: Bearer $MANTHAN_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "my-vision-model",
    "max_tokens": 800,
    "messages": [{"role": "user", "content": [
      {"type": "text", "text": "What is in this picture?"},
      {"type": "image_url", "image_url": {"url": "data:image/png;base64,'"$IMAGE"'"}}
    ]}]
  }'
```

```powershell title="Windows (PowerShell)"
$image = [Convert]::ToBase64String([IO.File]::ReadAllBytes("photo.png"))
$body = @{
  model = "my-vision-model"
  max_tokens = 800
  messages = @(@{ role = "user"; content = @(
    @{ type = "text"; text = "What is in this picture?" },
    @{ type = "image_url"; image_url = @{ url = "data:image/png;base64,$image" } }
  ) })
} | ConvertTo-Json -Depth 6
Invoke-RestMethod -Method Post -Uri "$env:MANTHAN_BASE_URL/chat/completions" `
  -Headers @{ Authorization = "Bearer $env:MANTHAN_API_KEY" } -ContentType "application/json" -Body $body
```

## Python (OpenAI SDK)

```python
import base64, os
from openai import OpenAI

client = OpenAI(base_url=os.environ["MANTHAN_BASE_URL"], api_key=os.environ["MANTHAN_API_KEY"])

with open("photo.png", "rb") as f:
    image = base64.b64encode(f.read()).decode()

reply = client.chat.completions.create(
    model="my-vision-model",
    max_tokens=800,
    messages=[{"role": "user", "content": [
        {"type": "text", "text": "What is in this picture?"},
        {"type": "image_url", "image_url": {"url": f"data:image/png;base64,{image}"}},
        # or, with features.vision_remote_urls on:
        # {"type": "image_url", "image_url": {"url": "https://images.example/photo.png"}},
    ]}],
)
print(reply.choices[0].message.content)
```

## JavaScript (OpenAI SDK)

```js
import fs from "node:fs";
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: process.env.MANTHAN_BASE_URL,
  apiKey: process.env.MANTHAN_API_KEY,
});

const image = fs.readFileSync("photo.png").toString("base64");
const reply = await client.chat.completions.create({
  model: "my-vision-model",
  max_tokens: 800,
  messages: [{ role: "user", content: [
    { type: "text", text: "What is in this picture?" },
    { type: "image_url", image_url: { url: `data:image/png;base64,${image}` } },
  ] }],
});
console.log(reply.choices[0].message.content);
```

Thinking models (such as Qwen3.5) spend tokens reasoning before they answer; give them a
`max_tokens` of several hundred, or the answer may be empty.

## Errors

All refusals are `400 unsupported_content_part` with `param` naming the part, for example
`messages[0].content[1].image_url.url`, and a message that says why: not a data URL (links
off), a type other than PNG, JPEG, WebP or GIF, too large, a private or local address, a link
that could not be fetched or took too long, or content that is not the image it claims to be.
