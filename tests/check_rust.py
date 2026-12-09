"""The Rust build against the Mojo build: the same bytes, the same errors.

Build the Rust module first: rust/build.sh. Give the corpus directory as an
argument to compare its documents too (tools/fetch_corpus.py downloads it).
"""
import dataclasses
import datetime as dt
import enum
import json
import math
import random
import struct
import sys
import uuid
from pathlib import Path

try:
    import numpy
except ImportError:  # The NumPy cases need it. All other cases run without it.
    numpy = None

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


# Each option bit of `dumps`. OPT_SERIALIZE_* (16, 4096, 8192) have no effect.
OPTION_BITS = (1, 2, 4, 8, 32, 64, 128, 256, 512, 1024, 2048)


def outcome(function, value, **arguments):
    """The bytes, or the type and the text of the error."""
    try:
        return function(value, **arguments)
    except Exception as error:  # noqa: BLE001 - the two builds must raise the same error
        return type(error).__name__, str(error)


COUNTS = {"bytes": 0, "error": 0}


def compare(name, value, expected, actual, arguments):
    assert actual == expected, f"{name} {arguments} {value!r:.300}\n  rust {actual!r:.300}\n  mojo {expected!r:.300}"
    COUNTS["bytes" if isinstance(expected, bytes) else "error"] += 1


def same_call(name, value, **arguments):
    expected = outcome(getattr(yjson, name), value, **arguments)
    actual = outcome(getattr(yjson_rs, name), value, **arguments)
    compare(name, value, expected, actual, arguments)


@dataclasses.dataclass
class Point:
    x: float
    y: float
    label: str = "p"
    _hidden: int = 7


@dataclasses.dataclass(slots=True)
class Slotted:
    id: int
    when: dt.datetime
    tags: list
    nested: object = None


@dataclasses.dataclass(frozen=True)
class Frozen:
    key: str
    value: object


class Color(enum.Enum):
    RED = "red"
    DEEP = 3


class Level(enum.IntEnum):
    LOW = 1
    HIGH = 2**40


class Text(str):
    pass


class Number(int):
    pass


class Rows(list):
    pass


class Table(dict):
    pass


class Custom:
    def __init__(self, payload):
        self.payload = payload


def default(value):
    if isinstance(value, Custom):
        return value.payload
    if isinstance(value, (set, frozenset)):
        return sorted(value, key=repr)
    raise TypeError


ZONES = (None, dt.timezone.utc, dt.timezone(dt.timedelta(hours=5, minutes=30)), dt.timezone(dt.timedelta(hours=-8)))


def random_moment(rng):
    return dt.datetime(
        rng.randrange(1, 9999), rng.randrange(1, 13), rng.randrange(1, 29), rng.randrange(24), rng.randrange(60),
        rng.randrange(60), rng.choice((0, 0, 1, 999999, rng.randrange(1000000))), tzinfo=rng.choice(ZONES),
    )


def random_array(rng):
    kind = rng.choice(("f8", "f4", "f2", "i8", "i4", "i2", "i1", "u8", "u4", "u2", "u1", "?", "M8[ms]", "M8[D]", ">i4"))
    shape = rng.choice(((0,), (1,), (3,), (4,), (9,), (300,), (2, 3), (3, 0), (2, 2, 5), (5, 7)))
    count = math.prod(shape)
    if kind == "?":
        flat = numpy.array([rng.random() < 0.5 for _ in range(count)], dtype=kind)
    elif kind.startswith("M8"):
        flat = numpy.array([rng.randrange(-(10**9), 10**11) for _ in range(count)], dtype="i8").astype(kind)
    elif "f" in kind:
        values = [rng.choice((0.0, -0.0, 1.5, 1e-7, 3.0e38, rng.uniform(-1e6, 1e6), rng.uniform(-1, 1), math.nan, math.inf))
                  for _ in range(count)]
        with numpy.errstate(over="ignore"):
            flat = numpy.array(values, dtype="f8").astype(kind)
    else:
        info = numpy.iinfo(numpy.dtype(kind))
        values = [rng.choice((0, 1, info.min, info.max, rng.randrange(info.min, info.max + 1),
                              rng.randrange(max(info.min, -99999), min(info.max, 99999) + 1))) for _ in range(count)]
        flat = numpy.array(values, dtype=kind)
    array = flat.reshape(shape)
    layout = rng.random()
    if layout < 0.1 and array.ndim > 1:
        return array.T  # not C-contiguous
    if layout < 0.2 and count > 1:
        return flat[::2]  # a strided view
    if layout < 0.3 and count:
        return flat[0]  # a scalar
    return array


def typed_value(rng, depth=0):
    """A value with the types that only the full serializer writes."""
    kind = rng.random()
    if depth > 3 or kind < 0.45:
        leaf = rng.randrange(16)
        if leaf == 0:
            return random_moment(rng)
        if leaf == 1:
            return random_moment(rng).date()
        if leaf == 2:
            moment = random_moment(rng)
            return moment.timetz() if rng.random() < 0.2 else moment.time()
        if leaf == 3:
            return uuid.UUID(int=rng.getrandbits(128) if rng.random() < 0.9 else rng.choice((0, 1, 2**128 - 1)))
        if leaf == 4:
            return rng.choice((Color.RED, Color.DEEP, Level.LOW, Level.HIGH))
        if leaf == 5:
            return rng.choice((Text("sub\n"), Number(-5), Number(2**70)))
        if leaf == 6:
            return rng.choice((2**53, 2**53 + 1, -(2**53) - 1, 2**62, 2**64 - 1, 2**64, 10**30, -(10**30)))
        if leaf == 7:
            return Custom(random_value(rng, 4))
        if leaf == 8:
            return rng.choice(({3, 1, 2}, frozenset("ab"), 1j, b"bytes", Ellipsis))
        if leaf == 9 and numpy is not None:
            return random_array(rng)
        return random_value(rng, 4)
    size = rng.choice((0, 1, 2, 3, 9, 17))
    if kind < 0.6:
        return [typed_value(rng, depth + 1) for _ in range(size)]
    if kind < 0.65:
        return tuple(typed_value(rng, depth + 1) for _ in range(size))
    if kind < 0.7:
        return Rows(typed_value(rng, depth + 1) for _ in range(size))
    if kind < 0.75:
        return Point(rng.random(), rng.uniform(-90, 90), random_string(rng))
    if kind < 0.8:
        return Slotted(rng.randrange(10**6), random_moment(rng), [typed_value(rng, depth + 1)], typed_value(rng, depth + 1))
    if kind < 0.83:
        return Frozen(random_string(rng), typed_value(rng, depth + 1))
    keys = [random_key(rng) for _ in range(size)]
    pairs = {key: typed_value(rng, depth + 1) for key in keys}
    return Table(pairs) if rng.random() < 0.15 else pairs


def random_key(rng):
    kind = rng.random()
    if kind < 0.7:
        return random_string(rng)
    if kind < 0.8:
        return rng.choice((0, 1, -7, 2**40, 2**63, 2**64 - 1, 2**64, rng.randrange(-(10**12), 10**12)))
    if kind < 0.85:
        return rng.choice((1.5, -0.0, 1e300, math.nan, math.inf))
    if kind < 0.9:
        return rng.choice((None, True, False))
    if kind < 0.94:
        return rng.choice((random_moment(rng), random_moment(rng).date(), random_moment(rng).time()))
    if kind < 0.97:
        return rng.choice((uuid.UUID(int=rng.getrandbits(128)), Color.RED, Level.LOW, Text("sub")))
    return rng.choice(((1, 2), b"k", Custom(1)))


def check_full(rng):
    """Options, callbacks and the types of the fallback: the same bytes or the same error."""
    def fragments(module):
        def convert(value):
            if isinstance(value, complex):
                return module.Fragment(b'{"re":%d}' % int(value.real))
            return default(value)
        return convert

    def both(name, value, **arguments):
        if "default" in arguments:
            expected = outcome(getattr(yjson, name), value, **{**arguments, "default": fragments(yjson)})
            actual = outcome(getattr(yjson_rs, name), value, **{**arguments, "default": fragments(yjson_rs)})
            compare(name, value, expected, actual, arguments)
        else:
            same_call(name, value, **arguments)

    for round_number in range(12000):
        value = typed_value(rng)
        option = 0
        for bit in OPTION_BITS:
            if rng.random() < 0.22:
                option |= bit
        both("dumps", value)
        both("dumps", value, option=option)
        both("dumps", value, default=default, option=option)
        if round_number % 3 == 0:
            both("dumps_socket", value)
            both("dumps_socket", value, default=default)
            both("dumps_socket", value, default=str, classify=lambda kind: ("payload",) if kind is Custom else None)
    # Each option bit alone and each pair, on one document with each type.
    document = {
        "when": dt.datetime(2024, 2, 29, 23, 59, 59, 123456),
        "utc": dt.datetime(2024, 2, 29, 23, 59, 59, tzinfo=dt.timezone.utc),
        "east": dt.datetime(2024, 2, 29, 23, 59, 59, 5, tzinfo=dt.timezone(dt.timedelta(hours=9))),
        "day": dt.date(1, 1, 1),
        "clock": dt.time(1, 2, 3, 4),
        "id": uuid.UUID(int=0x0123456789ABCDEF0123456789ABCDEF),
        "point": Point(1.5, -2.25),
        "slotted": Slotted(1, dt.datetime(1999, 12, 31), ["a"], {"z": 1, "a": 2}),
        "big": 2**53 + 1,
        "color": Color.RED,
        "level": Level.HIGH,
        "text": Text("t"),
        "number": Number(9),
        "rows": Rows([1, 2.5, "x", None]),
        "table": Table({"b": 1, "a": [True, False]}),
        "nested": [[1, 2], [3.5, 4.5], [], {}, [[["deep"]]], (1, "a", None)],
        "numbers": list(range(-20, 20)) + [10**9, 10**17, -(10**18), 2**63 - 1],
        "floats": [index / 7 for index in range(40)] + [1e22, 5e-324, 0.1, 100.0],
        3: "int key",
        2.5: "float key",
        None: "none key",
        dt.date(2020, 1, 2): "date key",
    }
    if numpy is not None:
        document["array"] = numpy.arange(24, dtype="f8").reshape(2, 3, 4) / 3
        document["ints"] = numpy.array([[1, -2, 10**15], [0, 10**17, -(2**63)]], dtype="i8")
        document["small"] = numpy.float32(0.1)
        document["dates"] = numpy.array(["2021-01-01T00:00:00.172", "1969-12-31"], dtype="M8[us]")
    for first in (0,) + OPTION_BITS:
        for second in (0,) + OPTION_BITS:
            both("dumps", document, option=first | second)
            both("dumps", document, option=first | second | 4)
            both("dumps", document, default=default, option=first | second | 4)
    both("dumps_socket", document, default=str)
    # Indented output at each depth, past the depth where the generic walker starts.
    for option in (1, 1 | 32, 1 | 4, 1 | 64):
        nested = {"k": [1, {"z": None, "a": 1.5}]}
        for _ in range(70):
            nested = {"k": [nested, 2], "a": {}}
            both("dumps", nested, option=option)
    # Callbacks that change the container they come from, and nested defaults.
    for name in ("dumps", "dumps_socket"):
        shrinking = [Custom(1), 2, 3]
        both(name, shrinking, default=lambda value: shrinking.clear() or 0)
        growing = {"a": Custom(1)}
        both(name, growing, default=lambda value: growing.update(b=1) or 0)
        both(name, Custom(1), default=lambda value: Custom(value.payload + 1) if value.payload < 300 else 0)
        both(name, Custom(1), default=lambda value: Custom(value.payload + 1) if value.payload < 200 else 0)
        both(name, [Custom(1)], default=lambda value: 1 / 0)
        both(name, [Custom(1)])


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
    check_full(rng)
    for path in sys.argv[1:]:
        for document in sorted(Path(path).glob("*.json")):
            same(json.loads(document.read_bytes()))
            print("  ", document.name)
    print(f"ok ({COUNTS['bytes']} documents with options and types, {COUNTS['error']} errors)")


if __name__ == "__main__":
    main()
