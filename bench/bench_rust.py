"""The Rust build against the Mojo build and orjson.

Build the Rust module first: rust/build.sh. The variants run in alternating rounds
and the fastest round counts. Pin the process to one core: taskset -c 2.
"""
import dataclasses
import datetime as dt
import sys
import time
import uuid
from functools import partial
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests"))
import orjson
from side_by_side import mojo as yjson
from side_by_side import rust as yjson_rs

try:
    import numpy
except ImportError:  # The NumPy cases need it.
    numpy = None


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


@dataclasses.dataclass
class User:
    id: int
    username: str
    email: str
    is_active: bool
    score: float


@dataclasses.dataclass(slots=True)
class Event:
    id: int
    kind: str
    at: dt.datetime
    owner: uuid.UUID


class Custom:
    def __init__(self, value):
        self.value = value


START = dt.datetime(2024, 1, 1, 12, 30, 15, 250000, tzinfo=dt.timezone.utc)
MOMENTS = [START + dt.timedelta(seconds=97 * index) for index in range(200)]
UUIDS = [uuid.UUID(int=(index + 1) * 0x9E3779B97F4A7C15F39CC0605CEDC834 % 2**128) for index in range(200)]
# Each case: the value, then the keyword arguments of dumps. orjson has no dumps_socket.
OPTION_CASES = {
    "100 dicts, OPT_INDENT_2": (ROWS, {"option": 1}),
    "100 dicts, OPT_SORT_KEYS": (ROWS, {"option": 32}),
    "100 dicts, indent + sort": (ROWS, {"option": 1 | 32}),
    "int keys, OPT_NON_STR_KEYS": ({index: index * 2 for index in range(300)}, {"option": 4}),
    "100 dicts, STRICT_INTEGER": (ROWS, {"option": 64}),
    "100 dicts, APPEND_NEWLINE": (ROWS, {"option": 1024}),
    "100 dataclasses": ([User(r["id"], r["username"], r["email"], r["is_active"], r["score"]) for r in ROWS], {}),
    "100 slots dataclasses": ([Event(i, "login", MOMENTS[i], UUIDS[i]) for i in range(100)], {}),
    "200 datetimes": (MOMENTS, {}),
    "200 naive datetimes": ([m.replace(tzinfo=None) for m in MOMENTS], {}),
    "200 UUIDs": (UUIDS, {}),
    "100 objects, default": ([Custom(index) for index in range(100)], {"default": lambda o: o.value}),
}
if numpy is not None:
    OPTION_CASES.update({
        "numpy f8, 100x100": (numpy.arange(10000, dtype="f8").reshape(100, 100) * 1.1, {"option": 16}),
        "numpy i8, 100x100": (numpy.arange(10000, dtype="i8").reshape(100, 100) * 977, {"option": 16}),
        "numpy f4, 10000": (numpy.arange(10000, dtype="f4") * numpy.float32(0.37), {"option": 16}),
        "numpy bool, 10000": (numpy.arange(10000) % 3 == 0, {"option": 16}),
    })
SOCKET_CASES = {
    "socket: 100 dicts": ROWS,
    "socket: 1000 small ints": list(range(1000)),
    "socket: 1000 floats": [index * 1.1 for index in range(1000)],
}


def once(call, loops):
    start = time.perf_counter_ns()
    for _ in range(loops):
        call()
    return (time.perf_counter_ns() - start) / loops


def measure(title, variants):
    """`variants` maps a library name to a call with no arguments."""
    # One loop count for every library: the slowest sets it.
    loops = max(50, int(10_000_000 / max(max(once(call, 50) for call in variants.values()), 1)))
    best = dict.fromkeys(variants, float("inf"))
    for _ in range(40):
        for name, call in variants.items():
            best[name] = min(best[name], once(call, loops))
    cells = "".join(f"{best[name]:>15.0f} ns" if name in best else f"{'-':>18}" for name in COLUMNS)
    print(f"{title:<28}{cells}{best['yjson_rs (Rust)'] / best['yjson (Mojo)']:>13.2f}x")


COLUMNS = ("orjson", "yjson (Mojo)", "yjson_rs (Rust)")


def main():
    print(f"python {sys.version.split()[0]}  orjson {orjson.__version__}  yjson {yjson.__version__}\n")
    print(f"{'':<28}" + "".join(f"{name:>18}" for name in COLUMNS) + f"{'Rust / Mojo':>14}")
    for title, value in CASES.items():
        assert yjson_rs.dumps(value) == yjson.dumps(value), title
        measure(title, {
            "orjson": partial(orjson.dumps, value),
            "yjson (Mojo)": partial(yjson.dumps, value),
            "yjson_rs (Rust)": partial(yjson_rs.dumps, value),
        })
    print()
    for title, (value, arguments) in OPTION_CASES.items():
        assert yjson_rs.dumps(value, **arguments) == yjson.dumps(value, **arguments), title
        measure(title, {
            "orjson": partial(orjson.dumps, value, **arguments),
            "yjson (Mojo)": partial(yjson.dumps, value, **arguments),
            "yjson_rs (Rust)": partial(yjson_rs.dumps, value, **arguments),
        })
    print()
    for title, value in SOCKET_CASES.items():
        assert yjson_rs.dumps_socket(value) == yjson.dumps_socket(value), title
        measure(title, {
            "yjson (Mojo)": partial(yjson.dumps_socket, value),
            "yjson_rs (Rust)": partial(yjson_rs.dumps_socket, value),
        })


if __name__ == "__main__":
    main()
