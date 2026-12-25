---
title: Files
description: Upload a file once with POST /v1/files, then list, download and delete it by id.
sidebar:
  order: 9
---

By the end of this page you will upload a file to Manthan Server, see it in your list, download
it again and delete it. The routes have the shape of OpenAI's Files API, so the SDKs' `files`
methods work.

Files are private: nobody else can see or fetch yours, and asking for someone else's file
answers 404 as if it did not exist. Your admin turns the Files API on with the flag
`features.files` and sets the limits:

- `files.max_bytes`: the largest single upload (default 25 MiB);
- `files.storage_per_user_mb`: everything you keep together (default 1024 MiB);
- `files.default_ttl`: when above `0s`, every upload is deleted after at most that long.

## Upload

The form has `file`, `purpose` (`chat`, `project`, `vision`, `audio` or `user_data`) and,
optionally, `expires_after_seconds`.

```bash title="macOS and Linux"
curl "$MANTHAN_BASE_URL/files" \
  -H "Authorization: Bearer $MANTHAN_API_KEY" \
  -F purpose=user_data \
  -F file=@notes.pdf \
  -F expires_after_seconds=86400
```

```json
{
  "id": "file_01…",
  "object": "file",
  "bytes": 48213,
  "created_at": 1798218438,
  "expires_at": 1798304838,
  "filename": "notes.pdf",
  "purpose": "user_data",
  "status": "uploaded",
  "content_type": "application/pdf"
}
```

`content_type` is read from the file's first bytes for common types (images, audio, PDF), so it
may differ from what your program declared.

## List, look up, download, delete

```bash title="macOS and Linux"
curl "$MANTHAN_BASE_URL/files?limit=20" -H "Authorization: Bearer $MANTHAN_API_KEY"
curl "$MANTHAN_BASE_URL/files?purpose=vision" -H "Authorization: Bearer $MANTHAN_API_KEY"
curl "$MANTHAN_BASE_URL/files/file_01…" -H "Authorization: Bearer $MANTHAN_API_KEY"
curl -o notes.pdf "$MANTHAN_BASE_URL/files/file_01…/content" -H "Authorization: Bearer $MANTHAN_API_KEY"
curl -X DELETE "$MANTHAN_BASE_URL/files/file_01…" -H "Authorization: Bearer $MANTHAN_API_KEY"
```

Lists are newest first; pass the answer's `last_id` as `after` for the next page. Downloads are
always sent as attachments, never shown in the browser.

```powershell title="Windows (PowerShell 7)"
$headers = @{ Authorization = "Bearer $env:MANTHAN_API_KEY" }
$file = Invoke-RestMethod -Method Post -Uri "$env:MANTHAN_BASE_URL/files" -Headers $headers `
  -Form @{ purpose = "user_data"; file = Get-Item "notes.pdf" }
Invoke-WebRequest -Uri "$env:MANTHAN_BASE_URL/files/$($file.id)/content" -Headers $headers -OutFile "copy.pdf"
Invoke-RestMethod -Method Delete -Uri "$env:MANTHAN_BASE_URL/files/$($file.id)" -Headers $headers
```

## Python (OpenAI SDK)

```python
import os
from openai import OpenAI

client = OpenAI(base_url=os.environ["MANTHAN_BASE_URL"], api_key=os.environ["MANTHAN_API_KEY"])

with open("notes.pdf", "rb") as f:
    uploaded = client.files.create(file=f, purpose="user_data")
print(uploaded.id, uploaded.bytes)

for item in client.files.list():
    print(item.id, item.filename)

client.files.content(uploaded.id).write_to_file("copy.pdf")
client.files.delete(uploaded.id)
```

## JavaScript (OpenAI SDK)

```js
import fs from "node:fs";
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: process.env.MANTHAN_BASE_URL,
  apiKey: process.env.MANTHAN_API_KEY,
});

const uploaded = await client.files.create({
  file: fs.createReadStream("notes.pdf"),
  purpose: "user_data",
});
const content = await client.files.content(uploaded.id);
fs.writeFileSync("copy.pdf", Buffer.from(await content.arrayBuffer()));
await client.files.delete(uploaded.id);
```

## Errors

| Status | Code | Why |
|---|---|---|
| 403 | `feature_disabled` (`param` `features.files`) | the Files API is off for you |
| 413 | `request_too_large` (`param` `files.max_bytes`) | the file is larger than one upload may be |
| 413 | `request_too_large` (`param` `files.storage_per_user_mb`) | your storage is full; delete files first |
| 400 | `invalid_body` | no `file` or `purpose`, a bad `purpose`, or an unknown field |
| 404 | `not_found` | no such file, someone else's file, or an expired one |

## For admins: where the bytes live

Uploads are stored in `{data.dir}/files` unless `files.dir` says otherwise
([settings](../../reference/settings/)). Each file is kept under a random name, never the name
it was uploaded with, and is written to a temporary file first, so a half upload is never seen.
Back this folder up together with the database ([Backups](../../admin/backups/)). Expired files
are deleted every few minutes.
