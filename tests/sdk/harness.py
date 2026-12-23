"""A scratch Manthan Server for the SDK suite and the load test (1.J). Standard library only.

It writes its own manthan.toml and data dir under a work directory, listens on the given loopback
port, and never touches the repository's manthan.toml or data/. Model files are referenced by
absolute path (read-only). Only processes this harness started are stopped: the server by PID,
and llama-server sidecars that are its children, by PID, if they outlive a graceful shutdown.
"""

import json
import os
import signal
import shutil
import socket
import subprocess
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
ADMIN_EMAIL = "loadtest-admin@example.test"
ADMIN_PASSWORD = "scratch-horse-battery-42"


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def find_binary(explicit=None):
    candidates = [explicit] if explicit else [
        REPO / "target/release/manthan-server",
        REPO / "target/debug/manthan-server",
    ]
    for c in candidates:
        if c and Path(c).is_file() and os.access(c, os.X_OK):
            return Path(c)
    return None


def toml_value(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return str(v)
    if isinstance(v, (list, tuple)):
        return "[" + ", ".join(toml_value(x) for x in v) + "]"
    return json.dumps(str(v))


def http(method, url, token=None, body=None, timeout=30):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method)
    if body is not None:
        req.add_header("content-type", "application/json")
    if token:
        req.add_header("authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            text = r.read().decode()
            return r.status, (json.loads(text) if text else None)
    except urllib.error.HTTPError as e:
        text = e.read().decode()
        try:
            return e.code, json.loads(text)
        except ValueError:
            return e.code, text


class ScratchServer:
    """`models` is a list of dicts written as [[models]] tables; `flags` raw TOML appended."""

    def __init__(self, workdir, models, flags="", port=None, metrics_port=None, binary=None,
                 models_dir=None, llama_server=None):
        self.workdir = Path(workdir)
        self.models = models
        self.flags = flags
        self.port = port or free_port()
        self.metrics_port = metrics_port or free_port()
        self.binary = find_binary(binary)
        self.models_dir = Path(models_dir or os.environ.get("MANTHAN_MODELS_DIR") or REPO / "models")
        self.llama_server = llama_server or shutil.which("llama-server")
        self.proc = None
        self.children = set()
        self.base = f"http://127.0.0.1:{self.port}"
        self.metrics = f"http://127.0.0.1:{self.metrics_port}/metrics"
        self.admin_token = None

    # -- setup ---------------------------------------------------------------------------------
    def write_config(self):
        data = self.workdir / "data"
        self.workdir.mkdir(parents=True, exist_ok=True)
        lines = [
            "[server]",
            f'bind = "127.0.0.1:{self.port}"',
            'shutdown_grace = "5s"',
            "",
            "[data]",
            f"dir = {json.dumps(str(data))}",
            "",
            "[database]",
            f"url = {json.dumps('sqlite://' + str(data / 'manthan.db') + '?mode=rwc')}",
            "",
            "[email]",
            'mailer = "log"',
            "",
            "[backends]",
            f"models_dir = {json.dumps(str(self.models_dir))}",
            f"llama_server.binary = {json.dumps(self.llama_server or 'llama-server')}",
            "",
            "[telemetry.metrics]",
            f'bind = "127.0.0.1:{self.metrics_port}"',
            "",
        ]
        for m in self.models:
            lines.append("[[models]]")
            lines += [f"{k} = {toml_value(v)}" for k, v in m.items()]
            lines.append("")
        lines.append(self.flags)
        self.config = self.workdir / "manthan.toml"
        self.config.write_text("\n".join(lines) + "\n")

    def cli(self, *args, stdin=None):
        return subprocess.run(
            [str(self.binary), "--config", str(self.config), *args],
            input=stdin, capture_output=True, text=True, check=False,
        )

    def start(self, ready_timeout=300):
        if self.binary is None:
            raise RuntimeError("manthan-server is not built (cargo build --release -p manthan-server)")
        self.write_config()
        r = self.cli("migrate")
        if r.returncode != 0:
            raise RuntimeError(f"migrate failed: {r.stderr}")
        r = self.cli("admin", "create-user", "--admin", "--email", ADMIN_EMAIL, "--password-stdin",
                     stdin=ADMIN_PASSWORD + "\n")
        if r.returncode != 0 and "exists" not in (r.stderr + r.stdout) and "taken" not in (r.stderr + r.stdout):
            raise RuntimeError(f"create-user failed: {r.stdout} {r.stderr}")
        self.log_path = self.workdir / "server.log"
        self.log = open(self.log_path, "ab")
        self.proc = subprocess.Popen(
            [str(self.binary), "--config", str(self.config), "serve"],
            stdout=self.log, stderr=subprocess.STDOUT, cwd=self.workdir,
        )
        deadline = time.time() + ready_timeout
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(f"server exited with {self.proc.returncode}; see {self.log_path}")
            self.track_children()
            try:
                status, _ = http("GET", f"{self.base}/readyz", timeout=2)
                if status == 200:
                    break
            except OSError:
                pass
            time.sleep(0.5)
        else:
            raise RuntimeError(f"server not ready after {ready_timeout}s; see {self.log_path}")
        self.admin_token = self.login(ADMIN_EMAIL, ADMIN_PASSWORD)
        return self

    def login(self, email, password):
        status, body = http("POST", f"{self.base}/auth/login", body={
            "email": email, "password": password, "token_delivery": "body"})
        if status != 200:
            raise RuntimeError(f"login failed: {status} {body}")
        return body["access_token"]

    def api_key(self, name="sdk", token=None):
        status, body = http("POST", f"{self.base}/v1/me/api-keys", token or self.admin_token,
                            {"name": name})
        if status != 201:
            raise RuntimeError(f"api key: {status} {body}")
        return body["key"]

    def admin(self, method, path, body=None):
        return http(method, f"{self.base}{path}", self.admin_token, body)

    def set_flag(self, key, value):
        status, body = self.admin("PUT", f"/admin/flags/{key}/override", {"value": value, "note": "loadtest"})
        if status != 200:
            raise RuntimeError(f"flag {key}: {status} {body}")

    # -- observation ---------------------------------------------------------------------------
    def track_children(self):
        if not self.proc:
            return
        r = subprocess.run(["pgrep", "-P", str(self.proc.pid)], capture_output=True, text=True)
        self.children |= {int(p) for p in r.stdout.split()}

    def rss_mb(self):
        """RSS of the server and of each live child (llama-server), in MiB."""
        self.track_children()
        out = {}
        for pid in [self.proc.pid, *sorted(self.children)]:
            r = subprocess.run(["ps", "-o", "rss=,comm=", "-p", str(pid)], capture_output=True, text=True)
            if r.stdout.strip():
                rss, comm = r.stdout.strip().split(None, 1)
                out[f"{Path(comm).name}:{pid}"] = round(int(rss) / 1024, 1)
        return out

    def scrape(self):
        with urllib.request.urlopen(self.metrics, timeout=5) as r:
            return r.read().decode()

    # -- teardown ------------------------------------------------------------------------------
    def stop(self):
        if not self.proc:
            return
        self.track_children()
        if self.proc.poll() is None:
            self.proc.send_signal(signal.SIGTERM)
            try:
                self.proc.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        for pid in self.children:
            r = subprocess.run(["ps", "-o", "comm=", "-p", str(pid)], capture_output=True, text=True)
            if "llama-server" not in r.stdout:
                continue  # gone (or the PID was reused by something else)
            # Our own sidecar outlived the shutdown: stop it by PID.
            os.kill(pid, signal.SIGTERM)
        self.log.close()
        self.proc = None

    def __enter__(self):
        return self.start()

    def __exit__(self, *exc):
        self.stop()
