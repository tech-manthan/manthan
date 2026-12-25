#!/usr/bin/env python3
"""The client libraries against a real Manthan Server running a real model.

    just clients-live --models-dir <dir with the test models> [--binary <manthan-server>]

Starts a scratch server (its own config, temp data dir and free port; model files are read in
place), creates an admin and a member with `manthan-server admin create-user`, signs the member
in and makes an API key, then runs the Python, TypeScript and Rust live suites, and stops
everything it started. Skips (exit 0, with a message) when the model, llama-server or the
server binary is missing, so it is safe offline. Standard library only.
"""

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
CLIENTS = HERE.parent
REPO = CLIENTS.parents[1]
sys.path.insert(0, str(REPO / "tests/sdk"))
import harness  # noqa: E402  (the scratch server of the OpenAI SDK suite)

DEFAULT_MODEL = "unsloth__Qwen3.5-0.8B-GGUF__Qwen3.5-0.8B-Q4_K_M.gguf"
DEFAULT_EMBED = "Qwen__Qwen3-Embedding-0.6B-GGUF__Qwen3-Embedding-0.6B-Q8_0.gguf"
MEMBER_EMAIL = "client-member@example.test"
MEMBER_PASSWORD = "scratch-member-battery-42"


def skip(message):
    print(f"SKIP clients-live: {message}")
    sys.exit(0)


def run(name, cmd, cwd, env):
    print(f"== {name}", flush=True)
    r = subprocess.run(cmd, cwd=cwd, env=env, check=False)
    print(f"== {name}: {'ok' if r.returncode == 0 else 'FAILED'}", flush=True)
    return r.returncode == 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--models-dir", default=os.environ.get("MANTHAN_MODELS_DIR"))
    ap.add_argument("--model", default=DEFAULT_MODEL)
    ap.add_argument("--embed", default=DEFAULT_EMBED, help="embedding model file; empty to skip")
    ap.add_argument("--binary", help="manthan-server binary (default: target/{release,debug})")
    ap.add_argument("--port", type=int, default=0)
    ap.add_argument("--only", choices=["python", "typescript", "rust"], action="append")
    args = ap.parse_args()

    models_dir = Path(args.models_dir or REPO / "models")
    if not (models_dir / args.model).is_file():
        skip(f"model file {models_dir / args.model} not found (pass --models-dir)")
    if not shutil.which("llama-server"):
        skip("llama-server not on PATH (scripts/setup-mac.sh)")
    if harness.find_binary(args.binary) is None:
        skip("manthan-server is not built (cargo build -p manthan-server, or pass --binary)")
    langs = args.only or ["python", "typescript", "rust"]

    models = [{
        "name": "client-chat", "backend": "llama_server", "path": args.model,
        "capabilities": ["chat", "completions", "tools", "json_schema"],
        "ctx_size": 4096, "parallel": 2, "load_mode": "always",
        # Qwen3.5 thinks by default; the suites want plain answers.
        "extra_args": ["--reasoning-budget", "0"],
    }]
    embed = bool(args.embed) and (models_dir / args.embed).is_file()
    if embed:
        models.append({"name": "client-embed", "backend": "llama_server", "path": args.embed,
                       "capabilities": ["embeddings"], "pooling": "last", "load_mode": "on_demand",
                       "ctx_size": 2048, "parallel": 1})
    workdir = Path(tempfile.mkdtemp(prefix="manthan-clients-"))
    server = harness.ScratchServer(workdir, models, port=args.port or None, binary=args.binary,
                                   models_dir=models_dir)
    ok = True
    try:
        server.start()
        r = server.cli("admin", "create-user", "--email", MEMBER_EMAIL, "--password-stdin",
                       stdin=MEMBER_PASSWORD + "\n")
        if r.returncode != 0:
            raise RuntimeError(f"create-user (member) failed: {r.stdout} {r.stderr}")
        member_token = server.login(MEMBER_EMAIL, MEMBER_PASSWORD)
        key = server.api_key("clients-live", token=member_token)
        env = dict(
            os.environ,
            MANTHANSDK_LIVE_BASE_URL=server.base,
            MANTHANSDK_LIVE_API_KEY=key,
            MANTHANSDK_LIVE_MODEL="client-chat",
            MANTHANSDK_LIVE_EMBED_MODEL="client-embed" if embed else "",
            MANTHANSDK_LIVE_USER_EMAIL=MEMBER_EMAIL,
            MANTHANSDK_LIVE_USER_PASSWORD=MEMBER_PASSWORD,
            MANTHANSDK_LIVE_ADMIN_EMAIL=harness.ADMIN_EMAIL,
            MANTHANSDK_LIVE_ADMIN_PASSWORD=harness.ADMIN_PASSWORD,
        )
        print(f"scratch server {server.base} (work dir {workdir})", flush=True)
        if "python" in langs:
            ok &= run("python", [sys.executable, "-m", "unittest", "-v", "test_live"],
                      CLIENTS / "python/tests", env)
        if "typescript" in langs:
            ok &= run("typescript", ["npm", "run", "--silent", "test:live"], CLIENTS / "typescript", env)
        if "rust" in langs:
            ok &= run("rust", ["cargo", "test", "-q", "-p", "manthan-client", "--test", "live", "--",
                               "--test-threads=1", "--nocapture"], REPO, env)
    finally:
        server.stop()
        shutil.rmtree(workdir, ignore_errors=True)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
