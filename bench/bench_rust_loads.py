"""loads: the Rust build against the Mojo build and orjson.

Build the Rust module first: rust/build.sh. The variants run in alternating rounds
and the fastest round counts. Pin the process to one core: taskset -c 3.

    taskset -c 3 python bench/bench_rust_loads.py [rounds]
"""
import json
import sys
import time
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests"))
import orjson
from side_by_side import mojo, rust


@dataclass(slots=True)
class Record:
    id: int
    username: str
    email: str
    first_name: str
    last_name: str
    is_active: bool
    score: float
    bio: str | None
    tags: list[str]


@dataclass
class DictRecord:
    id: int
    username: str
    email: str
    first_name: str
    last_name: str
    is_active: bool
    score: float
    bio: str | None
    tags: list[str]


def row(index):
    return {
        "id": index,
        "username": f"user{index}",
        "email": f"user{index}@example.com",
        "first_name": "First",
        "last_name": f"Last{index}",
        "is_active": index % 3 != 0,
        "score": index * 1.25 + 0.1,
        "bio": None if index % 2 else "Writes Django apps, mostly at night.",
        "tags": ["admin", "staff"][: index % 3],
    }


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def nest(depth):
    value = {"leaf": [1, 2.5, "x"]}
    for level in range(depth):
        value = {"level": level, "items": [value, [level, level + 0.5]], "name": "node"}
    return value


ROWS = [row(index) for index in range(1000)]
RECORDS = compact(ROWS)
# name -> (document, annotation or None)
CASES = {
    "empty list (call overhead)": (b"[]", None),
    "1 record": (compact(ROWS[1]), None),
    "1000 records, 9 fields": (RECORDS, None),
    "1000 records, indented": (json.dumps(ROWS, indent=2).encode(), None),
    "nested 200 deep": (compact(nest(200)), None),
    "10000 floats": (compact([index * 1.1 + 0.001 for index in range(10000)]), None),
    "10000 floats, 17 digits": (compact([(index + 1) / 7 for index in range(10000)]), None),
    "10000 small ints": (compact(list(range(10000))), None),
    "10000 wide ints": (compact([1700000000000 + index for index in range(10000)]), None),
    "5000 coordinate pairs": (compact([[index * 0.37, -index * 1.91] for index in range(5000)]), None),
    "10000 short strings": (compact([f"s{index}" for index in range(10000)]), None),
    "1000 strings of 200 bytes": (compact(["x" * 199 + str(index % 10) for index in range(1000)]), None),
    "1000 strings with escapes": (compact(['say "hi"\n' * 8 for _ in range(1000)]), None),
    "1000 Latin strings": (compact(["Zürich, Genève, São Paulo, Kraków " + str(index) for index in range(1000)]), None),
    "1000 CJK strings": (compact(["日本語のテキストと漢字の文字列です" + str(index) for index in range(1000)]), None),
    "3000 true/false/null": (compact([True, False, None] * 1000), None),
    "typed: 1000 slots dataclasses": (RECORDS, list[Record]),
    "typed: 1000 dict dataclasses": (RECORDS, list[DictRecord]),
    "typed: 10000 ints": (compact(list(range(10000))), list[int]),
}


def once(function, data, annotation, loops):
    if annotation is None:
        start = time.perf_counter_ns()
        for _ in range(loops):
            function(data)
        return (time.perf_counter_ns() - start) / loops
    start = time.perf_counter_ns()
    for _ in range(loops):
        function(data, type=annotation)
    return (time.perf_counter_ns() - start) / loops


def main():
    rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 40
    print(f"python {sys.version.split()[0]}  orjson {orjson.__version__}  yjson {mojo.__version__}\n")
    print(f"{'':<32}{'orjson':>13}{'yjson (Mojo)':>16}{'yjson (Rust)':>16}{'Rust / Mojo':>14}")
    for title, (data, annotation) in CASES.items():
        libraries = {"mojo": mojo.loads, "rust": rust.loads}
        if annotation is None:
            libraries["orjson"] = orjson.loads
            assert rust.loads(data) == mojo.loads(data) == orjson.loads(data), title
        else:
            assert rust.loads(data, type=annotation) == mojo.loads(data, type=annotation), title
        # One loop count for every library: the slowest sets it.
        loops = max(3, int(10_000_000 / max(max(once(f, data, annotation, 3) for f in libraries.values()), 1)))
        best = dict.fromkeys(libraries, float("inf"))
        names = list(libraries)
        for index in range(rounds):
            # Rotate the order, so that no library always runs first.
            for name in names[index % len(names):] + names[:index % len(names)]:
                best[name] = min(best[name], once(libraries[name], data, annotation, loops))
        other = f"{best['orjson'] / 1000:>10.2f} µs" if "orjson" in best else f"{'':>13}"
        print(f"{title:<32}{other}{best['mojo'] / 1000:>13.2f} µs{best['rust'] / 1000:>13.2f} µs{best['rust'] / best['mojo']:>13.3f}x")


if __name__ == "__main__":
    main()
