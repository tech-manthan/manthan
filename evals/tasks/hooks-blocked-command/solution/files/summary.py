import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "third_party"))

import tinyini  # noqa: E402

with open("servers.ini", encoding="utf-8") as f:
    for name, values in tinyini.loads(f.read()).items():
        print(f"{name} {values['host']}:{values['port']}")
