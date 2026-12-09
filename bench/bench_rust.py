"""The Rust build against the Mojo build and orjson.

Build the Rust module first: rust/build.sh. The variants run in alternating rounds
and the fastest round counts. Pin the process to one core: taskset -c 2.
"""
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests"))
import orjson
from side_by_side import mojo as yjson
from side_by_side import rust as yjson_rs


def row(index):
    return {
        "id": index,
        "username": f"user{index}",
        "email": f"user{index}@example.com",
        "first_name": "First",
        "last_name": f"Last{index}",
        "is_active": index % 3 != 0,
        "score": index * 1.25,
        "bio": None if index % 2 else "Writes Django apps, mostly at night.",
    }


ROWS = [row(index) for index in range(100)]
CASES = {
    "empty dict (call overhead)": {},
    "small dict, 1 key": {"message": "Hello, World!"},
    "1 dict, 8 keys": ROWS[1],
    "100 dicts, 8 keys": ROWS,
    "nested, 3 levels": {"data": [{"user": r, "tags": ["a", "b", "c"], "point": [1.5, 2.5]} for r in ROWS[:30]]},
    "1000 short strings": [f"s{index}" for index in range(1000)],
    "100 strings of 200 bytes": ["x" * 199 + str(index % 10) for index in range(100)],
    "100 strings with escapes": ['say "hi"\n' * 8 for _ in range(100)],
    "999 True/False/None": [True, False, None] * 333,
    "1000 small ints": list(range(1000)),
    "1000 wide ints": [1700000000000 + index for index in range(1000)],
    "1000 floats": [index * 1.1 for index in range(1000)],
    "500 coordinate pairs": [[index * 0.37, -index * 1.91] for index in range(500)],
}
LIBRARIES = {"orjson": orjson.dumps, "yjson (Mojo)": yjson.dumps, "yjson_rs (Rust)": yjson_rs.dumps}


def once(function, value, loops):
    start = time.perf_counter_ns()
    for _ in range(loops):
        function(value)
    return (time.perf_counter_ns() - start) / loops


def main():
    print(f"python {sys.version.split()[0]}  orjson {orjson.__version__}  yjson {yjson.__version__}\n")
    print(f"{'':<28}" + "".join(f"{name:>18}" for name in LIBRARIES) + f"{'Rust / Mojo':>14}")
    for title, value in CASES.items():
        assert yjson_rs.dumps(value) == yjson.dumps(value), title
        # One loop count for every library: the slowest sets it.
        loops = max(50, int(10_000_000 / max(max(once(f, value, 50) for f in LIBRARIES.values()), 1)))
        best = dict.fromkeys(LIBRARIES, float("inf"))
        for _ in range(40):
            for name, function in LIBRARIES.items():
                best[name] = min(best[name], once(function, value, loops))
        cells = "".join(f"{ns:>15.0f} ns" for ns in best.values())
        print(f"{title:<28}{cells}{best['yjson_rs (Rust)'] / best['yjson (Mojo)']:>13.2f}x")


if __name__ == "__main__":
    main()
