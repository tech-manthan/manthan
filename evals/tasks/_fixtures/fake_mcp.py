#!/usr/bin/env python3
"""A small MCP server on stdio for eval tasks (no network, no dependencies).

Usage: fake_mcp.py <spec.json>

The spec names the server and its tools. Each tool answers from a table keyed by the value of
one argument (`key`); "*" is the answer for any other value. An answer that starts with
"ERROR:" is returned as a tool error.

    {
      "name": "inventory",
      "tools": [
        {"name": "stock_level", "description": "...",
         "inputSchema": {"type": "object", "properties": {"sku": {"type": "string"}},
                         "required": ["sku"]},
         "key": "sku",
         "answers": {"A-1": "12 units", "*": "ERROR: unknown sku"}}
      ],
      "resources": [{"uri": "inventory://policy", "name": "policy", "text": "..."}]
    }

Messages are JSON-RPC 2.0, one per line, as the MCP stdio transport says.
"""

import json
import sys


def answer(tool, args):
    key = tool.get("key")
    value = args.get(key) if key else None
    table = tool.get("answers", {})
    if isinstance(value, (int, float)):
        value = str(value)
    if isinstance(value, str):
        value = value.strip()
    text = table.get(value) if isinstance(value, str) else None
    if text is None:
        text = table.get("*", "ERROR: no answer")
    if text.startswith("ERROR:"):
        return {"content": [{"type": "text", "text": text[6:].strip()}], "isError": True}
    return {"content": [{"type": "text", "text": text}], "isError": False}


def main():
    with open(sys.argv[1], encoding="utf-8") as f:
        spec = json.load(f)
    tools = spec.get("tools", [])
    resources = spec.get("resources", [])
    out = sys.stdout

    def send(msg):
        out.write(json.dumps(msg) + "\n")
        out.flush()

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        if not isinstance(msg, dict) or "id" not in msg or "method" not in msg:
            continue  # notifications and replies need no answer
        mid, method, params = msg["id"], msg["method"], msg.get("params") or {}
        if method == "initialize":
            caps = {"tools": {"listChanged": False}}
            if resources:
                caps["resources"] = {}
            result = {
                "protocolVersion": params.get("protocolVersion", "2025-06-18"),
                "capabilities": caps,
                "serverInfo": {"name": spec.get("name", "fake"), "version": "1.0.0"},
            }
        elif method == "ping":
            result = {}
        elif method == "tools/list":
            result = {
                "tools": [
                    {k: t[k] for k in ("name", "description", "inputSchema") if k in t}
                    for t in tools
                ]
            }
        elif method == "tools/call":
            tool = next((t for t in tools if t["name"] == params.get("name")), None)
            if tool is None:
                send({"jsonrpc": "2.0", "id": mid,
                      "error": {"code": -32602, "message": "unknown tool"}})
                continue
            result = answer(tool, params.get("arguments") or {})
        elif method == "resources/list":
            result = {"resources": [{"uri": r["uri"], "name": r["name"],
                                     "mimeType": "text/plain"} for r in resources]}
        elif method == "resources/read":
            r = next((r for r in resources if r["uri"] == params.get("uri")), None)
            if r is None:
                send({"jsonrpc": "2.0", "id": mid,
                      "error": {"code": -32002, "message": "resource not found"}})
                continue
            result = {"contents": [{"uri": r["uri"], "mimeType": "text/plain",
                                    "text": r["text"]}]}
        elif method in ("prompts/list",):
            result = {"prompts": []}
        elif method in ("resources/templates/list",):
            result = {"resourceTemplates": []}
        else:
            send({"jsonrpc": "2.0", "id": mid,
                  "error": {"code": -32601, "message": "method not found"}})
            continue
        send({"jsonrpc": "2.0", "id": mid, "result": result})


if __name__ == "__main__":
    main()
