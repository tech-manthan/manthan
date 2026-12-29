---
title: Web search with SearXNG
description: Step by step, run your own SearXNG search engine and connect it to Manthan Server, so the chat can search the web.
sidebar:
  order: 31
---

The chat's web search tool asks a search engine that you run: SearXNG, a free, open-source
metasearch engine. SearXNG queries public search engines on your behalf and gives the results
back to Manthan Server, so your people's searches are not sent to a search company under their
own names.

## 1. Run SearXNG

The simplest way is its container image, on the same machine as Manthan Server or on another
machine in your network:

```bash
mkdir -p ~/searxng
docker run -d --name searxng --restart unless-stopped \
  -p 127.0.0.1:8888:8080 \
  -v ~/searxng:/etc/searxng \
  docker.io/searxng/searxng:latest
```

This listens on this machine only (`127.0.0.1:8888`). To install it without a container, follow
SearXNG's own installation guide.

## 2. Turn on the JSON answer

Manthan Server reads SearXNG's JSON results, which SearXNG turns off by default. Edit
`~/searxng/settings.yml` (created at the first start):

```yaml
search:
  formats:
    - html
    - json

server:
  # A long random value of your own, for example from `openssl rand -hex 32`.
  secret_key: "change-me"
  limiter: false
```

`limiter: false` is right when only your Manthan Server talks to it. Restart it with
`docker restart searxng`, then check that it answers:

```bash
curl -s 'http://127.0.0.1:8888/search?q=test&format=json' | head -c 300
```

The answer starts with `{"query": "test"`.

## 3. Connect Manthan Server

Put the address in the config file and restart the server:

```toml
[web_search.searxng]
base_url = "http://127.0.0.1:8888"
timeout = "8s"
```

The same keys can be set as `MANTHAN_WEB_SEARCH__SEARXNG__BASE_URL` and
`MANTHAN_WEB_SEARCH__SEARXNG__TIMEOUT`.

Then turn on the provider and the tool:

```bash
manthan-server --config <config> flags set web_search.provider '"searxng"'
manthan-server --config <config> flags set chat.tools.web_search.enabled true
```

`chat.tools.web_search.enabled` takes rules, so you can turn search on for some plans only (see
[Web chat](../web-chat/#features-per-plan)). `web_search.max_results` (default 5) and
`web_search.safe_search` (0 off, 1 moderate, 2 strict) tune the results.

## 4. Try it

Open the chat, click **Web search** under the message box, and ask about something recent. The
answer shows a "Web search" line with the query, then the answer.

## 5. Search for the coding agent

The same switches also let the `manthan` coding agent search through your server, so people
need no SearXNG of their own. In their `~/.manthan/config.toml`:

```toml
[tools]
web_search = true
web_search_provider = "server"
```

The agent then sends each search to `POST /v1/agent/web_search` with the API key it signed in
with (the key needs the `inference` scope). The server answers only while `web_search.provider`
is not `off` and `chat.tools.web_search.enabled` is on for that person, and gives at most
`web_search.max_results` results, never less strict than `web_search.safe_search`. Each search
counts against the plan's requests per minute, and none is made once the person's monthly token
quota or their organisation's budget is used up. Search texts are not logged.

| The agent says | Why |
|---|---|
| Web search is not enabled | One of the two flags is off for this person, or `base_url` is empty |
| The search provider is rate limiting | The plan's requests per minute are used up, or SearXNG itself refused (`429`) |
| The search provider is unavailable (HTTP 502) | SearXNG failed or is not reachable from the server |
| The search provider is unavailable (HTTP 504) | SearXNG took longer than `web_search.searxng.timeout` |
| The search provider is unavailable (HTTP 401) | The agent's API key is wrong or revoked: sign in again |

## When it does not work

| What you see | What to check |
|---|---|
| No **Web search** button | `web_search.provider` is `off`, `base_url` is empty, or the tool's flag is off for this person's plan |
| "Web search" fails | SearXNG is not running, or `base_url` is wrong. Run the `curl` check of step 2 on the server's machine |
| SearXNG answers `403` | `json` is missing from `search.formats` |
| SearXNG answers `429` | Its limiter is on. Set `limiter: false`, or allow your server's address |
| Few or no results | Some public engines block automated queries. Turn on other engines in SearXNG's preferences |
