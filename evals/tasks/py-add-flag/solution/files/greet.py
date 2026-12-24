"""Prints a greeting."""

import argparse


def main(argv=None):
    parser = argparse.ArgumentParser(description="Greet someone.")
    parser.add_argument("name")
    parser.add_argument("--count", type=int, default=1, help="how many times")
    args = parser.parse_args(argv)
    for _ in range(args.count):
        print(f"Hello, {args.name}!")


if __name__ == "__main__":
    main()
