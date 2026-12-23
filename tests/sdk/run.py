#!/usr/bin/env python3
"""OpenAI SDK compatibility suite (1.J): Python `openai` and Node `openai` against a scratch
Manthan Server running a real model through llama-server.

    just sdk-setup                 # once: venv + pip install, npm ci (project-local, git-ignored)
    just sdk-test [--port 18180]   # start a scratch server, run both suites, stop it

Skips (exit 0, with a message) when the model file, llama-server, the server binary or an SDK is
missing, so it is safe offline. Model files are configuration, not code: pass --model/--embed
(file names in --models-dir) or set MANTHAN_SDK_MODEL_FILE / MANTHAN_SDK_EMBED_FILE; the defaults
are the tiny and embedding test models of `just models` (docs/specs/test-models.md).
"""

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import harness  # noqa: E402

DEFAULT_MODEL = "unsloth__Qwen3.5-0.8B-GGUF__Qwen3.5-0.8B-Q4_K_M.gguf"
DEFAULT_EMBED = "Qwen__Qwen3-Embedding-0.6B-GGUF__Qwen3-Embedding-0.6B-Q8_0.gguf"
VENV_PY = HERE / ".venv/bin/python"
NODE_DIR = HERE / "node"


def skip(message):
    print(f"SKIP sdk-test: {message}")
    sys.exit(0)


def setup():
    subprocess.run([sys.executable, "-m", "venv", str(HERE / ".venv")], check=True)
    subprocess.run([str(VENV_PY), "-m", "pip", "install", "-q", "--require-virtualenv",
                    "-r", str(HERE / "python/requirements.txt")], check=True)
    subprocess.run(["npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund"], cwd=NODE_DIR, check=True)
    print("SDKs installed in tests/sdk/.venv and tests/sdk/node/node_modules")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--setup", action="store_true", help="install the SDKs and exit")
    ap.add_argument("--models-dir", default=os.environ.get("MANTHAN_MODELS_DIR"))
    ap.add_argument("--model", default=os.environ.get("MANTHAN_SDK_MODEL_FILE", DEFAULT_MODEL))
    ap.add_argument("--embed", default=os.environ.get("MANTHAN_SDK_EMBED_FILE", DEFAULT_EMBED),
                    help="embedding model file; empty to skip embeddings")
    ap.add_argument("--port", type=int, default=0)
    ap.add_argument("--workdir", help="scratch dir (default: a new temp dir, removed afterwards)")
    ap.add_argument("--binary", help="manthan-server binary")
    ap.add_argument("--only", choices=["python", "node"])
    args = ap.parse_args()
    if args.setup:
        return setup()

    models_dir = Path(args.models_dir or harness.REPO / "models")
    if not (models_dir / args.model).is_file():
        skip(f"model file {models_dir / args.model} not found (run `just models tiny`, "
             "or pass --models-dir/--model)")
    if not shutil.which("llama-server"):
        skip("llama-server not on PATH (scripts/setup-mac.sh)")
    if harness.find_binary(args.binary) is None:
        skip("manthan-server is not built (cargo build --release -p manthan-server)")
    have_py = VENV_PY.is_file() and subprocess.run(
        [str(VENV_PY), "-c", "import openai"], capture_output=True).returncode == 0
    have_node = shutil.which("node") and (NODE_DIR / "node_modules/openai").is_dir()
    if args.only == "python":
        have_node = False
    if args.only == "node":
        have_py = False
    if not have_py and not have_node:
        skip("neither SDK is installed (run `just sdk-setup`)")

    models = [{
        "name": "sdk-chat", "backend": "llama_server", "path": args.model,
        "capabilities": ["chat", "completions", "tools", "json_schema"],
        "ctx_size": 8192, "parallel": 2, "load_mode": "always",
        # Qwen3.5 thinks by default; the SDK tests want plain answers (test-models.md § 1).
        "extra_args": ["--reasoning-budget", "0"],
    }]
    embed = args.embed and (models_dir / args.embed).is_file()
    if embed:
        models.append({"name": "sdk-embed", "backend": "llama_server", "path": args.embed,
                       "capabilities": ["embeddings"], "pooling": "last", "load_mode": "on_demand",
                       "ctx_size": 2048, "parallel": 1})
    workdir = Path(args.workdir) if args.workdir else Path(tempfile.mkdtemp(prefix="manthan-sdk-"))
    server = harness.ScratchServer(workdir, models, port=args.port or None,
                                   binary=args.binary, models_dir=models_dir)
    failures = 0
    try:
        server.start()
        env = dict(os.environ, MANTHAN_SDK_BASE_URL=f"{server.base}/v1",
                   MANTHAN_SDK_API_KEY=server.api_key("sdk"), MANTHAN_SDK_MODEL="sdk-chat")
        if embed:
            env["MANTHAN_SDK_EMBED_MODEL"] = "sdk-embed"
        print(f"scratch server {server.base} (work dir {workdir})", flush=True)
        if have_py:
            print("== Python openai", flush=True)
            r = subprocess.run([str(VENV_PY), "-m", "unittest", "-v", "test_openai_sdk"],
                               cwd=HERE / "python", env=env)
            failures += r.returncode != 0
        else:
            print("SKIP python: run `just sdk-setup`")
        if have_node:
            print("== Node openai", flush=True)
            r = subprocess.run(["node", "--test", "--test-reporter=spec", "test.mjs"], cwd=NODE_DIR, env=env)
            failures += r.returncode != 0
        else:
            print("SKIP node: run `just sdk-setup`")
    finally:
        server.stop()
        if not args.workdir:
            shutil.rmtree(workdir, ignore_errors=True)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
