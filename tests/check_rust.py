"""The Rust build against the Mojo build: the same bytes, the same errors.

Build the Rust module first: rust/build.sh. Give the corpus directory as an
argument to compare its documents too (tools/fetch_corpus.py downloads it).
"""
import json
import math
import random
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from side_by_side import mojo as yjson
from side_by_side import rust as yjson_rs


def same(value):
    expected = yjson.dumps(value)
    actual = yjson_rs.dumps(value)
    assert actual == expected, f"{value!r:.200}\n  rust {actual[:200]!r}\n  mojo {expected[:200]!r}"


def same_error(value):
    try:
        yjson.dumps(value)
    except TypeError as error:
        expected = str(error)
    else:
        raise AssertionError(f"yjson accepts {value!r:.100}")
    try:
        yjson_rs.dumps(value)
    except TypeError as error:
        assert str(error) == expected, f"{value!r:.100}: {error} != {expected}"
    else:
        raise AssertionError(f"yjson_rs accepts {value!r:.100}")


def random_string(rng):
    kind = rng.random()
    length = rng.choice((0, 1, 5, 31, 32, 33, 63, 64, 65, 100, 300))
    if kind < 0.5:
        return "".join(rng.choice("abcdefghij XYZ0123456789_-") for _ in range(length))
    if kind < 0.8:
        return "".join(chr(rng.randrange(0, 128)) for _ in range(length))
    return "".join(chr(rng.choice((rng.randrange(0, 0x800), rng.randrange(0x4E00, 0x4F00), 0x1F600))) for _ in range(length))


def random_value(rng, depth=0):
    kind = rng.random()
    if depth > 4 or kind < 0.5:
        leaf = rng.randrange(7)
        if leaf == 0:
            return rng.choice((0, 1, -1, 9, 10, 99, 100, 2**30 - 1, 2**30, 2**31, 2**60, 2**63 - 1, -(2**63), 2**64 - 1))
        if leaf == 1:
            return rng.randrange(-(10 ** rng.randrange(1, 19)), 10 ** rng.randrange(1, 19))
        if leaf == 2:
            return rng.choice((0.0, -0.0, 1.0, 1.5, 1e16, 1e-7, 123456.789, 5e-324, 1.7976931348623157e308, math.inf, -math.inf, math.nan))
        if leaf == 3:
            return struct.unpack("<d", struct.pack("<Q", rng.getrandbits(64)))[0]
        if leaf == 4:
            return rng.choice((None, True, False))
        return random_string(rng)
    size = rng.choice((0, 1, 2, 3, 8, 20))
    if kind < 0.7:
        return [random_value(rng, depth + 1) for _ in range(size)]
    if kind < 0.75:
        return tuple(random_value(rng, depth + 1) for _ in range(size))
    return {random_string(rng): random_value(rng, depth + 1) for _ in range(size)}


def main():
    rng = random.Random(20260)
    for _ in range(20000):
        same(random_value(rng))
    # Floats: random bit patterns, then each decimal exponent.
    for _ in range(200000):
        same(struct.unpack("<d", struct.pack("<Q", rng.getrandbits(64)))[0])
    for exponent in range(-330, 310):
        same(float(f"1e{exponent}"))
        same(float(f"1.2345678901234567e{exponent}"))
    # Strings: each byte at each position of the 32-byte and 64-byte scans, and a page end.
    for size in (1, 31, 32, 33, 63, 64, 65, 127, 128, 129, 4096, 5000):
        for code in range(0, 128):
            for position in (0, size // 2, size - 1):
                text = ["a"] * size
                text[position] = chr(code)
                same("".join(text))
    # Dicts: a repeated key object (the key cache), deleted entries, a split table, a key that is not a str.
    row_keys = ["id", "name", "a much longer key than thirty-two bytes, to take the memcpy path"]
    same([{key: index for key in row_keys} for index in range(50)])
    holes = {str(index): index for index in range(40)}
    for index in range(0, 40, 3):
        del holes[str(index)]
    same(holes)

    class Split:
        def __init__(self):
            self.a = 1
            self.b = "two"

    same(Split().__dict__)
    general = {1: 2}
    del general[1]
    general["k"] = [1.5]
    same(general)
    same({})
    same([])
    same([[]] * 3 + [{}] * 3)
    deep = []
    for _ in range(120):
        deep = [1, {"k": deep}]
    same(deep)
    for value in ({1: 2}, 2**64, -(2**63) - 1, [10**30], "\ud800", {"k": "\udc00"}):
        same_error(value)
    too_deep = []
    for _ in range(300):
        too_deep = [too_deep]
    same_error(too_deep)
    for path in sys.argv[1:]:
        for document in sorted(Path(path).glob("*.json")):
            same(json.loads(document.read_bytes()))
            print("  ", document.name)
    print("ok")


if __name__ == "__main__":
    main()
