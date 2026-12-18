#!/usr/bin/env python3
"""Benchmark one GGUF model under llama-server on this machine.

Starts llama-server bound to 127.0.0.1 on a random free port, measures:
  - load time (process start -> /health returns 200)
  - single-stream prompt processing (pp) and generation (tg) tokens/s
  - aggregate generation tokens/s with N concurrent requests (default 4)
  - RSS and macOS phys_footprint (includes Metal unified-memory buffers)
then stops the server it started (by PID). Only the standard library is used.

Token rates come from llama-server's own per-request `timings` object
(/completion endpoint, ignore_eos so every request generates exactly
--n-predict tokens, cache_prompt off so prompts are processed every time).
Aggregate throughput = total generated tokens / wall-clock time of the batch.

Example:
  scripts/bench_llama_server.py --model models/x.gguf --parallel 4 --ctx-size 32768
"""

from __future__ import annotations

import argparse
import json
import os
import re
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

WORDS = (
    "the gateway authenticates each request checks quotas routes it to a model "
    "queue and streams tokens back while the sidecar batches work on the gpu "
).split()


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def prompt_text(n_words: int, seed: int) -> str:
    # Different seed -> different text, so concurrent requests share no prefix.
    words = [WORDS[(i * 7 + seed * 13) % len(WORDS)] for i in range(n_words)]
    return f"Document {seed}:\n" + " ".join(words) + "\n\nSummary:"


def http_json(url: str, body: dict | None = None, timeout: float = 600) -> dict:
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read())


def rss_mib(pid: int) -> float:
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout
    return int(out.strip() or 0) / 1024


def footprint_mib(pid: int) -> float | None:
    """macOS phys_footprint: includes Metal (IOAccelerator) unified-memory buffers."""
    try:
        out = subprocess.run(["footprint", "-p", str(pid)], capture_output=True, text=True).stdout
    except FileNotFoundError:
        return None
    m = re.search(r"Footprint:\s*([\d.]+)\s*(KB|MB|GB)", out)
    if not m:
        return None
    v = float(m.group(1))
    return round(v / 1024 if m.group(2) == "KB" else v * 1024 if m.group(2) == "GB" else v)


def completion(base: str, seed: int, prompt_words: int, n_predict: int) -> dict:
    body = {
        "prompt": prompt_text(prompt_words, seed),
        "n_predict": n_predict,
        "ignore_eos": True,
        "cache_prompt": False,
        "temperature": 0.0,
    }
    t0 = time.perf_counter()
    r = http_json(base + "/completion", body)
    r["_wall"] = time.perf_counter() - t0
    return r


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--model", required=True)
    ap.add_argument("--mmproj")
    ap.add_argument("--ctx-size", type=int, default=32768)
    ap.add_argument("--parallel", type=int, default=4)
    ap.add_argument("--concurrency", type=int, default=4)
    ap.add_argument("--prompt-words", type=int, default=700, help="~1 token per word")
    ap.add_argument("--n-predict", type=int, default=256)
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--server", default="llama-server")
    ap.add_argument("--extra", default="", help="extra llama-server args, space separated")
    ap.add_argument("--json-out", help="write results as JSON here")
    args = ap.parse_args()

    port = free_port()
    base = f"http://127.0.0.1:{port}"
    cmd = [
        args.server, "--model", args.model,
        "--host", "127.0.0.1", "--port", str(port),
        "--ctx-size", str(args.ctx_size), "--parallel", str(args.parallel),
        "--metrics", "--jinja", "--no-webui",
    ]
    if args.mmproj:
        cmd += ["--mmproj", args.mmproj]
    if args.extra:
        cmd += args.extra.split()

    log = tempfile.NamedTemporaryFile(prefix="llama-bench-", suffix=".log", delete=False)
    print("cmd:", " ".join(cmd), file=sys.stderr)
    t_start = time.perf_counter()
    proc = subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT)
    print(f"llama-server pid {proc.pid}, port {port}, log {log.name}", file=sys.stderr)
    res: dict = {"model": os.path.basename(args.model), "cmd": cmd, "pid": proc.pid}
    try:
        while True:
            if proc.poll() is not None:
                raise RuntimeError(f"llama-server exited with {proc.returncode}; see {log.name}")
            try:
                urllib.request.urlopen(base + "/health", timeout=2)
                break
            except (urllib.error.URLError, ConnectionError, OSError):
                time.sleep(0.1)
            if time.perf_counter() - t_start > 300:
                raise RuntimeError("timeout waiting for /health")
        res["load_s"] = round(time.perf_counter() - t_start, 2)
        res["rss_after_load_mib"] = round(rss_mib(proc.pid))

        completion(base, 999, 50, 16)  # warm-up (Metal shader compile etc.)

        pp, tg = [], []
        for i in range(args.runs):
            t = completion(base, i, args.prompt_words, args.n_predict)["timings"]
            pp.append(t["prompt_per_second"])
            tg.append(t["predicted_per_second"])
            res.setdefault("prompt_tokens", t["prompt_n"])
        res["single_pp_tps"] = [round(x, 1) for x in pp]
        res["single_tg_tps"] = [round(x, 1) for x in tg]

        res["footprint_after_single_mib"] = footprint_mib(proc.pid)
        aggs, decode_aggs, per_stream = [], [], []
        for r in range(args.runs):
            out: list[dict] = []
            lock = threading.Lock()

            def worker(seed: int) -> None:
                x = completion(base, 100 + r * 10 + seed, args.prompt_words, args.n_predict)
                with lock:
                    out.append(x)

            ths = [threading.Thread(target=worker, args=(s,)) for s in range(args.concurrency)]
            t0 = time.perf_counter()
            for th in ths:
                th.start()
            for th in ths:
                th.join()
            wall = time.perf_counter() - t0
            gen = sum(x["timings"]["predicted_n"] for x in out)
            aggs.append(gen / wall)
            # Decode-only: generated tokens over the longest per-request generation time.
            decode_aggs.append(gen / (max(x["timings"]["predicted_ms"] for x in out) / 1000))
            per_stream.append(statistics.mean(x["timings"]["predicted_per_second"] for x in out))
        res["concurrency"] = args.concurrency
        res["agg_tg_tps"] = [round(x, 1) for x in aggs]
        res["agg_decode_tps"] = [round(x, 1) for x in decode_aggs]
        res["per_stream_tg_tps"] = [round(x, 1) for x in per_stream]
        res["rss_after_concurrent_mib"] = round(rss_mib(proc.pid))
        res["footprint_after_concurrent_mib"] = footprint_mib(proc.pid)
        res["median"] = {
            "single_pp_tps": round(statistics.median(pp), 1),
            "single_tg_tps": round(statistics.median(tg), 1),
            "agg_tg_tps": round(statistics.median(aggs), 1),
            "agg_decode_tps": round(statistics.median(decode_aggs), 1),
            "per_stream_tg_tps": round(statistics.median(per_stream), 1),
        }
        try:
            m = urllib.request.urlopen(base + "/metrics", timeout=5).read().decode()
            res["metrics_lines"] = len([ln for ln in m.splitlines() if ln.startswith("llamacpp:")])
        except urllib.error.URLError:
            res["metrics_lines"] = None
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        log.close()

    # With "-lv 4" in --extra, llama-server prints a device memory breakdown
    # (model weights / context (KV + recurrent state) / compute buffers).
    with open(log.name, encoding="utf-8", errors="replace") as f:
        breakdown = [
            re.sub(r"\s+", " ", ln.split("common_memory_breakdown_print:", 1)[1]).strip()
            for ln in f
            if "common_memory_breakdown_print:" in ln
        ]
    res["memory_breakdown"] = breakdown[-3:]
    res["log"] = log.name
    print(json.dumps(res, indent=2))
    if args.json_out:
        with open(args.json_out, "w") as f:
            json.dump(res, f, indent=2)
    return 0


if __name__ == "__main__":
    sys.exit(main())
