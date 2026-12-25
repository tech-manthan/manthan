"""Drive the manthan TUI in a pseudo-terminal: type a task, answer every approval with `y`.

Approvals are detected from the session transcript (JSONL), not the screen, because the TUI
redraws only changed cells. Usage: drive.py <manthan> <home> <raw log> <task>
"""
import glob, json, os, pty, select, sys, time, fcntl, termios, struct

binary, home, raw_path, task = sys.argv[1:5]
deadline = time.time() + 900
pid, fd = pty.fork()
if pid == 0:
    os.execv(binary, [binary])
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 45, 120, 0, 0))
raw = open(raw_path, "wb")

def pump(secs):
    end = time.time() + secs
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.1)
        if r:
            try:
                data = os.read(fd, 65536)
            except OSError:
                return False
            if not data:
                return False
            raw.write(data)
    return True

def entries():
    files = sorted(glob.glob(os.path.join(home, "projects", "*", "sessions", "*.jsonl")), key=os.path.getmtime)
    if not files:
        return []
    out = []
    for line in open(files[-1]):
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out

pump(3)
os.write(fd, task.encode())
pump(1)
os.write(fd, b"\r")
answered = 0
status = None
while time.time() < deadline:
    if not pump(1):
        break
    es = entries()
    asks = [e for e in es if e.get("type") == "item" and e["item"].get("type") == "approval_request"]
    if len(asks) > answered:
        p = asks[answered]["item"]["prompt"]
        print(f"approval {answered + 1}: {p['tool']} ({p['kind']}): {p['summary']} -> y", flush=True)
        pump(1.5)
        os.write(fd, b"y")
        answered += 1
    done = [e for e in es if e.get("type") == "turn_completed"]
    if done:
        status = done[-1].get("status")
        break
pump(3)
print(f"turn status: {status}; approvals answered: {answered}", flush=True)
os.write(fd, b"/quit\r")
pump(3)
try:
    os.kill(pid, 15)
except ProcessLookupError:
    pass
