import argparse

DATA = {"apples": 3, "pears": 5}


def main(argv=None):
    p = argparse.ArgumentParser(description="Fruit report")
    p.parse_args(argv)
    for k, v in sorted(DATA.items()):
        print(f"{k}: {v}")


if __name__ == "__main__":
    main()
