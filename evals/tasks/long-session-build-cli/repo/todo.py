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
        for i, t in enumerate(tasks, 1):
            print(f"{i}. [{'x' if t['done'] else ' '}] {t['text']}")
    else:
        print("usage: todo.py add TEXT | list", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
