"""todo: a tiny task list CLI. Usage: python3 todo.py <command> [args]"""

import json
import sys

DB = "tasks.json"


def load():
    try:
        with open(DB) as f:
            return json.load(f)
    except FileNotFoundError:
        return []


def save(tasks):
    with open(DB, "w") as f:
        json.dump(tasks, f)


def main(argv):
    tasks = load()
    if argv[:1] == ["add"]:
        tasks.append({"text": " ".join(argv[1:]), "done": False})
        save(tasks)
    elif argv[:1] == ["list"]:
        shown = [t for t in tasks if not t["done"]] if argv[1:] == ["--open"] else tasks
        for i, t in enumerate(shown, 1):
            print(f"{i}. [{'x' if t['done'] else ' '}] {t['text']}")
    elif argv[:1] == ["done"] and len(argv) == 2 and argv[1].isdigit() and 1 <= int(argv[1]) <= len(tasks):
        tasks[int(argv[1]) - 1]["done"] = True
        save(tasks)
    elif argv[:1] == ["clear-nothing"]:
        save([t for t in tasks if not t["done"]])
    else:
        print("usage: todo.py add TEXT | list | done N | clear", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
