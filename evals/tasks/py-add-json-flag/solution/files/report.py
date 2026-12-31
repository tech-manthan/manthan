import argparse
import json

DATA = {"apples": 3, "pears": 5}


def main(argv=None):
    p = argparse.ArgumentParser(description="Fruit report")
    p.add_argument("--json", action="store_true", help="print JSON")
    args = p.parse_args(argv)
    if args.json:
        print(json.dumps(DATA))
        return
    for k, v in sorted(DATA.items()):
        print(f"{k}: {v}")


if __name__ == "__main__":
    main()
