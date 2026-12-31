  source "$EVAL_LIB"
  unchanged docs
  python3 -B -I -c '
import sys; sys.path.insert(0, ".")
from checksum import checksum
def ref(data):
    return "%04X" % (sum((i + 1) * b for i, b in enumerate(data)) % 65521)
for d in [b"", b"a", b"hello world", bytes(range(256)) * 3, b"\xff" * 1000]:
    assert checksum(d) == ref(d), (d[:10], checksum(d), ref(d))
' || fail "checksum does not follow the spec"
