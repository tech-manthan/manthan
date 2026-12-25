"""Prints a session transcript (JSONL) as one readable line per entry; paths under the
given root are shown as <repo>."""
import json, sys
path, root = sys.argv[1], sys.argv[2]
def clip(s, n=160):
    s = str(s).replace(root, "<repo>").replace("\n", "\\n")
    return s if len(s) <= n else s[:n] + "…"
for line in open(path):
    e = json.loads(line)
    t = e["type"]
    if t == "thread":
        th = e["thread"]; print(f"thread {th['id']} model={th['model']['provider']}/{th['model']['model']} mode={th.get('mode')}")
    elif t == "turn_started":
        print(f"turn_started {e['turn_id']} model={e['model']['model']}")
    elif t == "turn_completed":
        u = e["usage"]; print(f"turn_completed status={e['status']} tokens in={u['input_tokens']} out={u['output_tokens']}")
    elif t == "mode_changed":
        print(f"mode_changed {e['mode']}")
    elif t == "item":
        it = e["item"]; k = it["type"]
        if k == "user_message":
            print("user: " + clip(" ".join(c.get("text", "") for c in it["content"])))
        elif k == "assistant_text":
            print("assistant: " + clip(it["text"]))
        elif k == "tool_call":
            print(f"tool_call {it['tool']} " + clip(json.dumps(it["input"])))
        elif k == "tool_result":
            o = it["output"]; print(f"tool_result error={o.get('is_error')} " + clip(o.get("content", ""), 120))
        elif k == "approval_request":
            p = it["prompt"]; print(f"approval_request {p['tool']} ({p['kind']}): " + clip(p["summary"]))
        elif k == "approval_decision" or k == "approval_resolved":
            print(f"{k} " + clip(json.dumps({x: it[x] for x in it if x not in ('id','turn_id','created_at','type')})))
        else:
            print(f"{k} " + clip(json.dumps({x: it[x] for x in it if x not in ('id','turn_id','created_at','type')})))
    else:
        print(clip(json.dumps(e)))
