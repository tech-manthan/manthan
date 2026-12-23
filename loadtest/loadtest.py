#!/usr/bin/env python3
"""Manthan Server load test (1.J). Standard library plus `oha` (Homebrew) for the overflow burst.

Starts a scratch server (tests/sdk/harness.py: own config, data dir and port; never the live
server), runs one scenario, writes a JSON result file and stops the server and its llama-server
sidecars. Run the heavy scenarios one at a time on the 16 GB Mac:

    just loadtest concurrency   # 1 → 8 → 16 concurrent streams on the main model
    just loadtest mixed         # main model + an on-demand second model
    just loadtest disconnect    # clients drop mid-stream: slots freed, billing stops
    just loadtest overflow      # queue overflow → 429 with Retry-After (oha burst + streams)

Model files are configuration: --main / --second (file names in --models-dir), or the env vars
MANTHAN_LOADTEST_MAIN_FILE / MANTHAN_LOADTEST_SECOND_FILE. Defaults are the test models of
docs/specs/test-models.md that the live server also uses.
"""

import argparse
import http.client
import json
import os
import platform
import shutil
import tempfile
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "tests/sdk"))
import harness  # noqa: E402

DEFAULT_MAIN = "unsloth__Qwen3-4B-Instruct-2507-GGUF__Qwen3-4B-Instruct-2507-Q4_K_M.gguf"
DEFAULT_SECOND = "unsloth__Qwen3.5-0.8B-GGUF__Qwen3.5-0.8B-Q4_K_M.gguf"
PROMPT = ("Write a short story, about 150 words, about a lighthouse keeper who finds a message "
          "in a bottle. Use plain prose.")


def pct(values, p):
    if not values:
        return None
    values = sorted(values)
    k = (len(values) - 1) * p / 100
    lo, hi = int(k), min(int(k) + 1, len(values) - 1)
    return round(values[lo] + (values[hi] - values[lo]) * (k - lo), 3)


def stream(port, key, model, max_tokens, disconnect_after=None, prompt=PROMPT):
    """One streaming chat request. Returns timings, tokens and status."""
    body = json.dumps({
        "model": model, "stream": True, "max_tokens": max_tokens, "temperature": 0.7,
        "stream_options": {"include_usage": True},
        "messages": [{"role": "user", "content": prompt}],
    })
    out = {"model": model, "status": None, "ttft": None, "chunks": 0, "completion_tokens": None,
           "duration": None, "retry_after": None, "request_id": None, "disconnected": False}
    start = time.perf_counter()
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=600)
    try:
        conn.request("POST", "/v1/chat/completions", body, {
            "content-type": "application/json", "authorization": f"Bearer {key}"})
        resp = conn.getresponse()
        out["status"] = resp.status
        out["request_id"] = resp.getheader("x-request-id")
        if resp.status != 200:
            out["retry_after"] = resp.getheader("retry-after")
            out["error"] = resp.read().decode()[:300]
            return out
        first = last = None
        while True:
            line = resp.readline()
            if not line:
                break
            line = line.strip()
            if not line.startswith(b"data: "):
                continue
            data = line[6:]
            if data == b"[DONE]":
                break
            chunk = json.loads(data)
            if chunk.get("usage"):
                out["completion_tokens"] = chunk["usage"].get("completion_tokens")
            for choice in chunk.get("choices", []):
                delta = choice.get("delta") or {}
                if delta.get("content") or delta.get("reasoning_content"):
                    now = time.perf_counter()
                    first = first or now
                    last = now
                    out["chunks"] += 1
            if disconnect_after and out["chunks"] >= disconnect_after:
                out["disconnected"] = True
                out["disconnected_at"] = time.time()
                conn.sock.shutdown(2)
                break
        if first:
            out["ttft"] = round(first - start, 3)
            gen = (last - first) if last and last > first else None
            tokens = out["completion_tokens"] or out["chunks"]
            out["tokens_per_s"] = round((tokens - 1) / gen, 2) if gen and tokens > 1 else None
    except (OSError, http.client.HTTPException) as e:
        out["error"] = repr(e)
    finally:
        out["duration"] = round(time.perf_counter() - start, 3)
        conn.close()
    return out


def run_concurrent(n, fn):
    results = [None] * n
    def worker(i):
        results[i] = fn(i)
    threads = [threading.Thread(target=worker, args=(i,)) for i in range(n)]
    t0 = time.perf_counter()
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    return results, time.perf_counter() - t0


class MemorySampler(threading.Thread):
    def __init__(self, server, every=0.5):
        super().__init__(daemon=True)
        self.server, self.every, self.peak, self.stop_ = server, every, {}, threading.Event()

    def run(self):
        while not self.stop_.is_set():
            try:
                for name, mb in self.server.rss_mb().items():
                    self.peak[name] = max(self.peak.get(name, 0), mb)
            except Exception:  # noqa: BLE001 - a process may exit between calls
                pass
            self.stop_.wait(self.every)

    def finish(self):
        self.stop_.set()
        self.join()
        return self.peak


def summarise(results, wall):
    ok = [r for r in results if r["status"] == 200 and r["ttft"] is not None]
    tokens = sum((r["completion_tokens"] or r["chunks"]) for r in ok)
    per_stream = [r["tokens_per_s"] for r in ok if r.get("tokens_per_s")]
    return {
        "requests": len(results), "ok": len(ok),
        "status_counts": {str(s): sum(1 for r in results if r["status"] == s)
                          for s in sorted({r["status"] for r in results}, key=str)},
        "ttft_p50": pct([r["ttft"] for r in ok], 50), "ttft_p95": pct([r["ttft"] for r in ok], 95),
        "tokens_per_s_per_stream_p50": pct(per_stream, 50),
        "tokens_per_s_per_stream_min": min(per_stream) if per_stream else None,
        "completion_tokens": tokens, "wall_s": round(wall, 2),
        "total_tokens_per_s": round(tokens / wall, 2) if wall else None,
    }


def model_state(server, name):
    status, body = server.admin("GET", "/admin/models")
    for m in body["data"]:
        if m["name"] == name:
            return m["runtime"]
    return None


def loadtest_plan(server):
    status, body = server.admin("POST", "/admin/plans", {
        "name": "loadtest", "display_name": "Load test", "rpm": 100000, "tokens_per_day": 100000000,
        "concurrent_streams": 64, "max_context": 4096, "max_output_tokens": 1024,
        "allowed_models": ["*"], "priority_max": "interactive"})
    assert status == 201, body
    status, me = harness.http("GET", f"{server.base}/v1/me", server.admin_token)
    status, body = server.admin("PATCH", f"/admin/users/{me['id']}", {"plan": "loadtest"})
    assert status == 200, body
    server.set_flag("limits.max_concurrent_per_key", 0)


def main_model(args, parallel):
    return {"name": "main", "backend": "llama_server", "path": args.main,
            "capabilities": ["chat", "completions", "tools"], "ctx_size": args.ctx_size,
            "parallel": parallel, "load_mode": "always"}


def scenario_concurrency(server, key, args):
    out = {"levels": []}
    for c in args.levels:
        rounds = 2 if c == 1 else 1
        sampler = MemorySampler(server)
        sampler.start()
        results, wall = run_concurrent(c, lambda i: [stream(server.port, key, "main", args.max_tokens)
                                                     for _ in range(rounds)])
        peak = sampler.finish()
        flat = [r for rs in results for r in rs]
        level = summarise(flat, wall)
        level.update(concurrency=c, rounds=rounds, peak_rss_mb=peak)
        print(json.dumps(level), flush=True)
        out["levels"].append(level)
    return out


def scenario_mixed(server, key, args):
    out = {}
    out["second_before"] = model_state(server, "second")
    sampler = MemorySampler(server)
    sampler.start()
    def fn(i):
        model = "main" if i % 2 == 0 else "second"
        return stream(server.port, key, model, args.max_tokens)
    results, wall = run_concurrent(args.mixed_streams, fn)
    peak = sampler.finish()
    for model in ("main", "second"):
        out[model] = summarise([r for r in results if r["model"] == model], wall)
    out["peak_rss_mb"] = peak
    out["second_after_load"] = model_state(server, "second")
    # Idle unload.
    t0 = time.time()
    while time.time() - t0 < args.idle_unload + 90:
        state = model_state(server, "second")
        if state and state["state"] == "unloaded":
            break
        time.sleep(2)
    out["second_unloaded_after_s"] = round(time.time() - t0, 1)
    out["second_after_idle"] = model_state(server, "second")
    out["rss_after_idle_mb"] = server.rss_mb()
    # Cold load again, this time with the main model idle.
    out["second_cold_idle_gpu"] = stream(server.port, key, "second", 32)
    print(json.dumps(out), flush=True)
    return out


def metric(text, name):
    total = 0.0
    found = False
    for line in text.splitlines():
        if line.startswith(name) and not line.startswith("#"):
            try:
                total += float(line.rsplit(" ", 1)[1])
                found = True
            except ValueError:
                pass
    return total if found else None


def scenario_disconnect(server, key, args):
    before = server.scrape()
    results, _ = run_concurrent(args.disconnect_streams, lambda i: stream(
        server.port, key, "main", 512, disconnect_after=args.disconnect_after))
    dropped = max(r.get("disconnected_at", 0) for r in results)
    # Slots free again?
    freed_after = None
    t0 = time.time()
    while time.time() - t0 < 30:
        state = model_state(server, "main")
        if state and state["slots_busy"] == 0:
            freed_after = round(time.time() - dropped, 3)
            break
        time.sleep(0.05)
    time.sleep(2.5)  # usage events are flushed every second
    status, events = server.admin("GET", "/admin/usage/events?limit=50")
    by_id = {e["request_id"]: e for e in events["data"]}
    billed = []
    for r in results:
        e = by_id.get(r["request_id"])
        billed.append({"received_chunks": r["chunks"], "billed_completion_tokens": e and e["completion_tokens"],
                       "status": e and e["status"], "duration_ms": e and e["duration_ms"]})
    after = server.scrape()
    out = {
        "streams": len(results), "disconnect_after_chunks": args.disconnect_after,
        "slots_free_after_s": freed_after, "billing": billed,
        "cancel_metric_lines": [l for l in after.splitlines() if "cancel" in l and not l.startswith("#")][:12],
        "metric_lines_before": [l for l in before.splitlines() if "cancel" in l and not l.startswith("#")][:12],
    }
    # Then a normal request still works.
    out["after"] = stream(server.port, key, "main", 16)
    print(json.dumps(out), flush=True)
    return out


def scenario_overflow(server, key, args):
    server.set_flag("ops.queue.max_depth", args.queue_depth)
    out = {"queue_depth": args.queue_depth, "parallel": args.parallel}
    results, wall = run_concurrent(args.overflow_streams, lambda i: stream(server.port, key, "main", 64))
    out["streams"] = summarise(results, wall)
    out["streams"]["retry_after_values"] = sorted({r["retry_after"] for r in results if r["status"] == 429})
    oha = shutil.which("oha")
    if oha:
        body = json.dumps({"model": "main", "max_tokens": 16,
                           "messages": [{"role": "user", "content": "Say hello."}]})
        cmd = [oha, "--no-tui", "--output-format", "json", "-n", str(args.oha_requests),
               "-c", str(args.oha_requests), "-m", "POST", "-H", "content-type: application/json",
               "-H", f"authorization: Bearer {key}", "-d", body,
               f"http://127.0.0.1:{server.port}/v1/chat/completions"]
        r = subprocess.run(cmd, capture_output=True, text=True)
        try:
            report = json.loads(r.stdout)
            out["oha"] = {"status_code_distribution": report.get("statusCodeDistribution"),
                          "summary": report.get("summary"),
                          "command": " ".join(c if " " not in c else repr(c) for c in cmd).replace(key, "$KEY")}
        except ValueError:
            out["oha"] = {"error": r.stdout[-500:] + r.stderr[-500:]}
    text = server.scrape()
    out["rejected_metric_lines"] = [l for l in text.splitlines()
                                    if ("429" in l or "rejected" in l or "queue_full" in l) and not l.startswith("#")][:12]
    print(json.dumps(out), flush=True)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("scenario", choices=["concurrency", "mixed", "disconnect", "overflow"])
    ap.add_argument("--models-dir", default=os.environ.get("MANTHAN_MODELS_DIR"))
    ap.add_argument("--main", default=os.environ.get("MANTHAN_LOADTEST_MAIN_FILE", DEFAULT_MAIN))
    ap.add_argument("--second", default=os.environ.get("MANTHAN_LOADTEST_SECOND_FILE", DEFAULT_SECOND))
    ap.add_argument("--port", type=int, default=18180)
    ap.add_argument("--metrics-port", type=int, default=18181)
    ap.add_argument("--workdir", help="scratch dir for config and data (default: a new temp dir)")
    ap.add_argument("--out", help="JSON result file (default: loadtest/results/<scenario>.json)")
    ap.add_argument("--parallel", type=int, default=4, help="llama-server slots of the main model")
    ap.add_argument("--ctx-size", type=int, default=8192)
    ap.add_argument("--max-tokens", type=int, default=128)
    ap.add_argument("--levels", type=int, nargs="+", default=[1, 8, 16])
    ap.add_argument("--mixed-streams", type=int, default=8)
    ap.add_argument("--idle-unload", type=int, default=30)
    ap.add_argument("--disconnect-streams", type=int, default=4)
    ap.add_argument("--disconnect-after", type=int, default=10)
    ap.add_argument("--queue-depth", type=int, default=2)
    ap.add_argument("--overflow-streams", type=int, default=16)
    ap.add_argument("--oha-requests", type=int, default=24)
    args = ap.parse_args()
    args.workdir = args.workdir or tempfile.mkdtemp(prefix=f"manthan-loadtest-{args.scenario}-")
    args.out = args.out or str(HERE / "results" / f"{args.scenario}.json")

    models_dir = Path(args.models_dir or harness.REPO / "models")
    for f in [args.main] + ([args.second] if args.scenario == "mixed" else []):
        if not (models_dir / f).is_file():
            print(f"SKIP loadtest: {models_dir / f} not found")
            return
    models = [main_model(args, args.parallel)]
    if args.scenario == "mixed":
        models.append({"name": "second", "backend": "llama_server", "path": args.second,
                       "capabilities": ["chat", "completions"], "ctx_size": 4096, "parallel": 2,
                       "load_mode": "on_demand", "idle_unload": f"{args.idle_unload}s",
                       "extra_args": ["--reasoning-budget", "0"]})
    flags = "[flags.models]\nmin_resident = \"0s\"\n" if args.scenario == "mixed" else ""
    server = harness.ScratchServer(args.workdir, models, flags=flags, port=args.port,
                                   metrics_port=args.metrics_port, models_dir=models_dir)
    result = {"scenario": args.scenario, "machine": platform.platform(),
              "started": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "args": vars(args)}
    t0 = time.time()
    try:
        server.start()
        result["startup_s"] = round(time.time() - t0, 1)
        result["rss_idle_mb"] = server.rss_mb()
        loadtest_plan(server)
        key = server.api_key("loadtest")
        fn = {"concurrency": scenario_concurrency, "mixed": scenario_mixed,
              "disconnect": scenario_disconnect, "overflow": scenario_overflow}[args.scenario]
        result["result"] = fn(server, key, args)
        result["rss_end_mb"] = server.rss_mb()
    finally:
        server.stop()
        Path(args.out).write_text(json.dumps(result, indent=2))
        print(f"wrote {args.out}")


if __name__ == "__main__":
    main()
