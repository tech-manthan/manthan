"""Runs one program inside the sandbox container.

Reads one JSON object on stdin:
  {"language": "python"|"javascript", "code": str, "files": [{"name", "content"}],
   "limits": {"timeout_ms", "max_output_bytes", "max_files", "max_file_bytes"}}
writes the files and the program to the work directory, runs it with the time limit, and prints
one JSON line: exit code, stdout, stderr (each cut to the limit), whether it timed out, and the
regular files the program wrote under `out/` (base64, at most the limits).
"""

import base64
import json
import os
import re
import signal
import subprocess
import sys
import tempfile

WORK = "/work"
NAME = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9._-]{0,99}$")


def answer(**fields):
    sys.stdout.write(json.dumps(fields) + "\n")
    sys.stdout.flush()


def read_cut(path, limit):
    with open(path, "rb") as f:
        data = f.read(limit + 1)
    cut = len(data) > limit
    return data[:limit].decode("utf-8", "replace"), cut


def collect(out_dir, max_files, max_file_bytes):
    files, more = [], False
    if not os.path.isdir(out_dir) or os.path.islink(out_dir):
        return files, more
    for root, dirs, names in os.walk(out_dir, followlinks=False):
        dirs[:] = sorted(d for d in dirs if not os.path.islink(os.path.join(root, d)))
        for name in sorted(names):
            path = os.path.join(root, name)
            try:
                st = os.lstat(path)
            except OSError:
                continue
            if not os.path.isfile(path) or os.path.islink(path):
                continue
            if len(files) >= max_files:
                more = True
                return files, more
            rel = os.path.relpath(path, out_dir)
            entry = {"name": rel, "size": st.st_size, "data": None}
            if st.st_size <= max_file_bytes:
                with open(path, "rb") as f:
                    entry["data"] = base64.b64encode(f.read(max_file_bytes + 1)[:max_file_bytes]).decode()
            files.append(entry)
    return files, more


def main():
    try:
        job = json.loads(sys.stdin.read())
        limits = job["limits"]
        language = job["language"]
        code = job["code"]
    except (ValueError, KeyError, TypeError):
        answer(exit_code=None, stderr="bad request", timed_out=False, files=[])
        return
    timeout = max(1, int(limits.get("timeout_ms", 10000))) / 1000
    max_out = int(limits.get("max_output_bytes", 65536))
    for f in job.get("files", []):
        name = f.get("name", "")
        if not NAME.match(name) or name in ("main.py", "main.js", "out"):
            answer(exit_code=None, stderr="bad file name", timed_out=False, files=[])
            return
        with open(os.path.join(WORK, name), "w", encoding="utf-8") as out:
            out.write(f.get("content", ""))
    os.makedirs(os.path.join(WORK, "out"), exist_ok=True)
    if language == "python":
        main_file, cmd = "main.py", ["python3", "-I", "main.py"]
    elif language == "javascript":
        main_file, cmd = "main.js", ["node", "main.js"]
    else:
        answer(exit_code=None, stderr="unknown language", timed_out=False, files=[])
        return
    with open(os.path.join(WORK, main_file), "w", encoding="utf-8") as out:
        out.write(code)
    stdout = tempfile.NamedTemporaryFile(dir="/tmp", delete=False)
    stderr = tempfile.NamedTemporaryFile(dir="/tmp", delete=False)
    timed_out, code_ = False, None
    try:
        proc = subprocess.Popen(
            cmd, cwd=WORK, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr,
            start_new_session=True,
        )
        try:
            code_ = proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            timed_out = True
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except OSError:
                pass
            proc.wait()
    finally:
        stdout.close()
        stderr.close()
    out_text, out_cut = read_cut(stdout.name, max_out)
    err_text, err_cut = read_cut(stderr.name, max_out)
    files, more = collect(
        os.path.join(WORK, "out"),
        int(limits.get("max_files", 5)),
        int(limits.get("max_file_bytes", 524288)),
    )
    answer(
        exit_code=None if timed_out or code_ is None or code_ < 0 else code_,
        stdout=out_text, stderr=err_text, stdout_truncated=out_cut, stderr_truncated=err_cut,
        timed_out=timed_out, files=files, files_truncated=more,
    )


if __name__ == "__main__":
    main()
