"""The Rust parser against the Mojo parser: the same values, the same errors.

Build the Rust module first: rust/build.sh. Run from the tests directory with no
PYTHONPATH, so that `mojo` is build/yjson<EXT_SUFFIX> or the installed wheel:

    python check_rust_loads.py [build/jsonexamples]

Each input must give the same value with the same types from the two builds, or
the same exception: class, message, position and document. Inputs: generated
documents, numbers and strings of each shape, invalid UTF-8, each prefix of some
documents, mutated documents, the suite's fixtures, and `loads(data, type=...)`
with dataclasses. Stops at the first difference.
"""
import dataclasses
import lzma
import math
import random
import struct
import sys
import typing
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Optional

sys.path.insert(0, str(Path(__file__).resolve().parent))
from side_by_side import mojo, rust

ROOT = Path(__file__).resolve().parents[1]
sys.setrecursionlimit(20000)  # documents nest 1,024 deep
UNSET = object()
checked = 0


def same(a, b):
    if type(a) is not type(b):
        return False
    if isinstance(a, float):
        return struct.pack("<d", a) == struct.pack("<d", b)
    if isinstance(a, str):
        # The size differs when one str has a wider kind than its characters need.
        return a == b and sys.getsizeof(a) == sys.getsizeof(b)
    if isinstance(a, list):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    if isinstance(a, dict):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b)) and all(same(a[k], b[k]) for k in a)
    if dataclasses.is_dataclass(a):
        names = {f.name for f in dataclasses.fields(a)}
        names.update(getattr(a, "__dict__", ()), getattr(b, "__dict__", ()))
        return all(same(getattr(a, name, UNSET), getattr(b, name, UNSET)) for name in names)
    return a == b


def outcome(module, data, options):
    try:
        return module.loads(data, **options), None
    except Exception as error:
        detail = (type(error), str(error))
        if isinstance(error, mojo.JSONDecodeError):
            detail += (error.msg, error.pos, error.lineno, error.colno, error.doc)
        return None, detail


def show(value):
    try:
        return repr(value)[:300]
    except Exception as error:  # a dataclass with an empty slot has no repr
        return f"<{type(value).__name__}: repr raises {error!r}>"


def check(data, **options):
    """The two builds decode `data` to the same value, or raise the same error."""
    global checked
    checked += 1
    expected, expected_error = outcome(mojo, data, options)
    actual, actual_error = outcome(rust, data, options)
    if expected_error != actual_error:
        raise AssertionError(f"{show(data)} {options}\n  rust {show(actual_error)}\n  mojo {show(expected_error)}")
    if expected_error is None and not same(actual, expected):
        raise AssertionError(f"{show(data)} {options}\n  rust {show(actual)}\n  mojo {show(expected)}")
    return expected_error is None


# ---- generated text ----

SPACES = ("", "", "", "", " ", " ", "\n", "\t", "\r\n", "  ", "\n    ", " " * 17, "\n" + " " * 40, " \t\r\n ")
EDGE_INTS = (0, 2**30 - 1, 2**30, 2**31, 2**32, 2**53, 2**62, 2**63 - 1, 2**63, 2**64 - 1, 2**64, 10**18, 10**19, 10**20)
FIXED_NUMBERS = (
    "-0", "0", "-0.0", "0.0", "0e0", "-0e-0", "0E+5", "1e400", "-1e400", "1e-400", "-1e-400", "0.0e400", "0e999999",
    "1E308", "1.7976931348623157e308", "1.7976931348623158e308", "1.7976931348623159e308", "2e308", "4.9e-324",
    "2.4e-324", "2.5e-324", "5e-325", "2.2250738585072011e-308", "2.2250738585072014e-308", "1e22", "1e23", "1e-22",
    "1e-23", "9007199254740992", "9007199254740993", "9007199254740992.0", "9007199254740993.0", "9007199254740993e0",
    "9007199254740992e22", "9007199254740992e23", "9007199254740992e-22", "0.1", "0.30000000000000004", "123456789012345678",
    "1234567890123456789", "12345678901234567890", "123456789012345678901", "18446744073709551615", "18446744073709551616",
    "-9223372036854775808", "-9223372036854775809", "-18446744073709551615", "9223372036854775807", "9223372036854775808",
    "1.2345678", "1.23456789", "1.234567890", "0.12345678", "0.123456789012345678", "0.1234567890123456789",
    "1.123456789012345678", "1.1234567890123456789", "12.12345678901234567", "123.12345678901234567",
    "0.00000000", "0.000000001", "100000000.00000000", "1.00000000e0", "99999999.99999999", "0.99999999999999999999",
)
BAD_NUMBERS = (
    "01", "-", "+1", "1.", ".5", "1e", "1e+", "1e-", "-01", "1.e5", "0x10", "1_0", "--1", "1..2", "1e1.5", "NaN", "Infinity",
    "-Infinity", "00", "-00", "0.", "-.5", "1E", "12a", "1.5.5", "-a", "0e", "0.e1", "1e+-1", "- 1", "1 .5", "1e 5", "1.0E+",
    "0123456789012345678901", "-0123", "1.2e3.4", "1,5", "1.e", "12345678901234567890.", "12345678901234567890e",
    "1.12345678901234567890e", "123456789012345678901234567890e+", "0.0000000000000000000000000000000000000000x",
)
ESCAPES = ('\\"', "\\\\", "\\/", "\\b", "\\f", "\\n", "\\r", "\\t")
BAD_PIECES = (
    "\\ud800", "\\udc00", "\\ud800\\u0041", "\\ud800x", "\\ud800\\n", "\\ud800\\ud800", "\\udfff\\ud800", "\\x41", "\\u12g4",
    "\\u12", "\\", "\\u", "\\ud83d\\u", "\\ud83d\\ude0", "\\ud83d\\ude0g", "\\ud83d\\", "\\U0041", "\\a", "\\0", "\\'", "\x00",
    "\x1f", "\n", "\t", "\\u 123", "\\u+123", "\\uD83D\\uDE", "\\uD83D\\u00e9",
)
COMMON_KEYS = ("id", "name", "active", "score", "tags", "address", "created_at", "description", "a", "", "x" * 8, "y" * 16,
               "z" * 17, "k" * 64, "k" * 65, "user_id", "user_name", "timestamp", "coordinates", "é", "名前")
ASCII = "".join(chr(code) for code in range(0x20, 0x7F) if chr(code) not in '"\\')
HEX = "0123456789abcdefABCDEF"


def random_double(rng):
    while True:
        value = struct.unpack("<d", struct.pack("<Q", rng.getrandbits(64)))[0]
        if math.isfinite(value):
            return value


def digits(rng, count):
    return "".join(rng.choice("0123456789") for _ in range(count))


def number_text(rng):
    kind = rng.randrange(14)
    if kind == 0:
        return str(rng.randrange(-1000, 1000))
    if kind == 1:
        return str(rng.randrange(-(10 ** rng.randrange(1, 30)), 10 ** rng.randrange(1, 30)))
    if kind == 2:
        return str(rng.choice((1, -1)) * rng.choice(EDGE_INTS) + rng.randrange(-2, 3))
    if kind == 3:
        return repr(random_double(rng))
    if kind == 4:
        return f"{rng.uniform(-1e6, 1e6):.{rng.randrange(0, 25)}f}"
    if kind == 5:
        return f"{rng.randrange(0, 10 ** rng.randrange(1, 25))}{rng.choice('eE')}{rng.choice(('', '+', '-'))}{rng.randrange(0, 400)}"
    if kind == 6:
        tail = f"e{rng.randrange(-50, 50)}" if rng.random() < 0.5 else ""
        return "0." + "0" * rng.randrange(0, 40) + str(rng.randrange(1, 10**20)) + tail
    if kind == 7:
        return rng.choice(FIXED_NUMBERS)
    if kind == 8:
        # Long digit strings, with or without a fraction and an exponent.
        text = rng.choice(("", "-")) + rng.choice("123456789") + digits(rng, rng.choice((17, 18, 19, 20, 21, 30, 63, 64, 65, 100, 1000)))
        if rng.random() < 0.5:
            text += "." + digits(rng, rng.choice((1, 7, 8, 9, 19, 20, 70)))
        if rng.random() < 0.3:
            text += f"e{rng.randrange(-400, 400)}"
        return text
    if kind == 9:
        # Fractions at the 8-digit word and at the 19-digit limit.
        return f"{rng.randrange(-99999, 99999)}.{digits(rng, rng.choice((1, 7, 8, 9, 10, 15, 16, 17, 18, 19, 20)))}"
    if kind == 10:
        return rng.choice(("1", "12", "")) + "0" * rng.randrange(1, 30) + "." + "0" * rng.randrange(1, 30) + rng.choice(("", "1", "e5"))
    if kind == 11:
        return rng.choice(BAD_NUMBERS)
    if kind == 12:
        exponent = rng.choice((99999, 100000, 100001, 1000000, 99999999999999999999))
        return f"{rng.choice((0, 1, 123))}e{rng.choice(('', '+', '-'))}{exponent}"
    return f"{2**53 + rng.randrange(-2, 3)}{rng.choice(('', '.0', 'e0', 'e22', 'e23', 'e-22', 'e-23', '.5'))}"


def string_body(rng, bad=0.03):
    parts = []
    for _ in range(rng.choice((0, 1, 1, 2, 3, 5, 9, 20))):
        kind = rng.randrange(11)
        if kind < 3:
            parts.append("".join(rng.choice(ASCII) for _ in range(rng.choice((1, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 70)))))
        elif kind == 3:
            parts.append("".join(chr(rng.randrange(0x80, 0x100)) for _ in range(rng.randrange(1, 12))))
        elif kind == 4:
            parts.append(chr(rng.randrange(0x100, 0x800)))
        elif kind == 5:
            ranges = ((0x800, 0x1000), (0x1000, 0xD000), (0xD000, 0xD800), (0xE000, 0x10000))
            parts.append("".join(chr(rng.randrange(*rng.choice(ranges))) for _ in range(rng.randrange(1, 12))))
        elif kind == 6:
            parts.append(chr(rng.choice((0x10000, 0x1F600, 0x8FFFF, 0x90000, 0xFFFFF, 0x100000, 0x10FFFF))))
        elif kind == 7:
            parts.append(rng.choice(ESCAPES))
        elif kind == 8:
            code = rng.choice((0, 0x1F, 0x41, 0x7F, 0x80, 0xFF, 0x7FF, 0x800, 0xD7FF, 0xE000, 0xFFFF, rng.randrange(0, 0xD800)))
            parts.append("\\u" + "".join(c.upper() if rng.random() < 0.5 else c for c in f"{code:04x}"))
        elif kind == 9:
            parts.append("\\u%04X\\u%04x" % (rng.randrange(0xD800, 0xDC00), rng.randrange(0xDC00, 0xE000)))
        elif rng.random() < bad:
            parts.append(rng.choice(BAD_PIECES))
        else:
            parts.append(digits(rng, rng.randrange(1, 10)) + " ")
    return "".join(parts)


def key_text(rng):
    kind = rng.randrange(10)
    if kind < 6:
        return rng.choice(COMMON_KEYS)
    if kind < 8:
        return "".join(rng.choice("abcxyz_") for _ in range(rng.choice((1, 2, 7, 8, 9, 12, 15, 16, 17, 40, 63, 64, 65, 100))))
    return string_body(rng)


def space(rng):
    return rng.choice(SPACES)


def value_text(rng, depth, budget, bad=0.02):
    """One JSON value as text. `budget` is a one-item list with the nodes that remain."""
    budget[0] -= 1
    kind = rng.random()
    if depth > 6 or budget[0] <= 0 or kind < 0.55:
        leaf = rng.randrange(9)
        if leaf < 3:
            return number_text(rng)
        if leaf < 6:
            return '"' + string_body(rng) + '"'
        if rng.random() < bad:
            return rng.choice(("tru", "nul", "fals", "True", "nil", "truee", "nulll", "falsE", "t", "f", "n", "", "'a'", "undefined"))
        return ("true", "false", "null")[leaf - 6]
    size = rng.choice((0, 1, 2, 3, 4, 5, 8, 20))
    fault = rng.randrange(8) if rng.random() < bad else -1
    if kind < 0.8:
        items = [space(rng) + value_text(rng, depth + 1, budget, bad) + space(rng) for _ in range(size)]
        text = "[" + (space(rng) if not items else "") + ("" if fault == 0 else ",").join(items)
        return text + (",]", "", "}", "]]", "]")[fault - 1 if 1 <= fault <= 4 else 4]
    items = []
    for _ in range(size):
        colon = (":", "", "::", "=")[fault - 4] if 5 <= fault <= 7 else ":"
        items.append(f'{space(rng)}"{key_text(rng)}"{space(rng)}{colon}{space(rng)}{value_text(rng, depth + 1, budget, bad)}{space(rng)}')
    text = "{" + (space(rng) if not items else "") + ("" if fault == 0 else ",").join(items)
    return text + (",}", "", "]", "}}", "}")[fault - 1 if 1 <= fault <= 4 else 4]


def document(rng, bad=0.02):
    return space(rng) + value_text(rng, 0, [rng.choice((5, 30, 100, 300))], bad) + space(rng)


def mutate(rng, source):
    data = bytearray(source)
    kind = rng.randrange(5)
    if kind == 0 and data:
        del data[rng.randrange(len(data)):]
    elif kind == 1 and data:
        data[rng.randrange(len(data))] = rng.randrange(256)
    elif kind == 2:
        data.insert(rng.randrange(len(data) + 1), rng.choice(b'[]{},:"\\ 0123456789.eE+-tfnu\n\t\x00\xff\x80\xe3'))
    elif kind == 3 and data:
        del data[rng.randrange(len(data))]
    else:
        data = data[:rng.randrange(len(data) + 1)] + data[rng.randrange(len(data) + 1):]
    return bytes(data)


def each_form(text):
    """Checks a document as str, bytes, bytearray and memoryview."""
    ok = check(text)
    data = text.encode("utf-8")
    check(data)
    check(bytearray(data))
    check(memoryview(data))
    return ok


# ---- the untyped parser ----

PREFIX_DOCUMENTS = (
    '{"id": 12345, "name": "Ada Lovelace", "active": true, "score": -12.5e-3, "tags": ["a", "b\\n", "\\u00e9\\ud83d\\ude00"],'
    ' "address": {"city": "Zürich", "zip": null, "geo": [47.3769, 8.5417]}, "big": 123456789012345678901234567890, "f": false}',
    '[1, -2, 3.25, 4e5, 0, -0.0, 1.7976931348623157e308, 18446744073709551615, 0.12345678901234567, [[], {}, [[1, 2, 3, 4, 5]]]]',
    '  [ "日本語のテキスト" , "😀 emoji" , "\\"quoted\\\\\\/\\b\\f\\n\\r\\t" , "\\uD834\\uDD1E" , "latin é ü ñ" , "" ]  ',
    '{"a much longer key than sixteen bytes": {"k\\u0065y": [true, false, null]}, "": 0, "twelve_bytes": 1e-7}\n',
)


def check_structure():
    for text in ("", " ", "\n", "[", "]", "{", "}", ",", ":", '"', "[]", "{}", "[[]]", "[{}]", '{"a":[]}', "[1 2]", "[1,,2]", "[,1]",
                 "[1,]", "{,}", '{"a":1,}', '{"a" 1}', '{"a":}', '{"a"}', "{1:2}", "{a:1}", '{"a":1 "b":2}', '{"a":1,,"b":2}', "[}",
                 "{]", "{}{}", "[][]", "1 2", "nul", "tru", "fals", "truee", "nullx", "true false", "\x00", "[1]\x00", "\x00[1]",
                 '"abc', '"abc\\', "﻿[]", "[1]﻿", "\t\n\r [true]\t\n\r ", "\v[]", "\f[]", " []", "[ ]",
                 '{"a":1,"a":2,"b":3,"a":4}', '{"":""}', '{"a":{"a":{"a":{}}}}', "[null,true,false]", "nulltrue", "//", "/**/1", "[1]//",
                 "{'a':1}", "[1;2]", '{"a";1}'):
        each_form(text)
    for data in (b"\xef\xbb\xbf{}", b"\xef\xbb\xbf", b"\xef\xbb", b"\xef", b"\xff", b"[\xff]", b"\xfe\xff", b"\x00", b"[1]\x00", b"1\x002",
                 b" " * 100 + b"1" + b" " * 100, b"\n" * 15 + b"[" + b" " * 16 + b"]" + b"\t" * 17, b" " * 15 + b"\x0b1", b" " * 31 + b"\x0c"):
        check(data)
        check(bytearray(data))
    check(memoryview(b"[1, 2]")[::2])
    for other in (42, None, 1.5, ["[]"], ("[]",), {"a": 1}, object()):
        check(other)
    # Depth: the limit, containers that stay open, and the mixed forms.
    for depth in (1, 2, 255, 256, 257, 1023, 1024, 1025, 2000):
        each_form("[" * depth + "]" * depth)
        each_form('{"k":' * depth + "1" + "}" * depth)
        each_form('[{"k":' * (depth // 2) + "[]" + "}]" * (depth // 2))
        each_form("[" * depth)
        each_form('{"k":' * depth)
        each_form("[" * depth + "1" + "]" * (depth - 1))
        each_form("[1,[2,[3," * (depth // 3) + '"x"' + "]]]" * (depth // 3))
    check("[" * 100000)
    check('{"a":' * 100000)
    # Long arrays: the stack moves from its inline block to the heap. Then an error with items on it.
    for count in (1, 2, 3, 4, 5, 6, 255, 256, 257, 258, 511, 512, 513, 1024, 1025, 5000):
        for item in ("1", "1.5", '"s"', "null", "[]", "{}", '"é"', "[1,2]", '{"a":[1]}'):
            body = ",".join([item] * count)
            check(f"[{body}]")
            check(f"[[{body}],[{body}]]")
            check(f"[{body},]")
            check(f"[{body}")
            check(f'[{body},[{body},{{"k":[{body},x]}}]]')
    for width in range(0, 7):
        for offset in (0, 1, 3, 254, 255, 256, 257, 300):
            inner = "[" + ",".join(f'"{index}"' for index in range(width)) + "]"
            check("[" + "0," * offset + ",".join([inner] * 5) + "]")
    # Whitespace runs of each length, before and after each token.
    for count in range(0, 40):
        for white in (" ", "\n", "\t", "\r", " \n\t\r"):
            run = (white * count)[:count]
            check(f'{run}[{run}1{run},{run}"a"{run},{run}{{{run}"k"{run}:{run}null{run}}}{run}]{run}')
            check(f"{run}\x0b")
            check(f"[{run}\x01]")


def check_keys():
    # More keys than the cache has slots. Then rows with the same keys in several orders.
    names = [f"key_{index}" for index in range(5000)]
    each_form("{" + ",".join(f'"{name}":{index}' for index, name in enumerate(names)) + "}")
    rng = random.Random(7)
    for _ in range(40):
        rows = []
        keys = rng.sample(names, rng.randrange(1, 12)) + list(COMMON_KEYS[:rng.randrange(0, 9)])
        for _ in range(rng.randrange(1, 30)):
            if rng.random() < 0.3:
                rng.shuffle(keys)
            picked = keys if rng.random() < 0.8 else rng.sample(keys, rng.randrange(1, len(keys) + 1))
            rows.append("{" + ",".join(f'"{key}":{index}' for index, key in enumerate(picked)) + "}")
        check("[" + ",".join(rows) + "]")
    # Keys of each length that differ in the first, a middle or the last byte.
    for length in range(0, 70):
        base = "".join(chr(97 + index % 26) for index in range(length))
        variants = [base]
        for position in {0, length // 2, max(length - 1, 0), max(length - 8, 0), min(7, max(length - 1, 0))}:
            if length:
                variants.append(base[:position] + "#" + base[position + 1:])
        variants += [base + "x", base[:-1], base + "é", "\\u0061" + base[1:]]
        check("[" + ",".join("{" + ",".join(f'"{key}":{index}' for index, key in enumerate(variants)) + "}" for _ in range(3)) + "]")
        check("{" + ",".join(f'"{key}":"{key}"' for key in variants * 2) + "}")


def check_numbers(rng):
    wrappers = ("{}", "[{}]", "[{},{}]", '{{"a":{}}}', " {} ", "[{} ]", "[ {},{} ,{}]", '{{"a":{} , "b":{}}}', "{}x", "[{}x]", "{},", "[{}e]",
                "{}.", "[{}.]", "{}-", "[{}-1]", "{}\x00", "[[{}],[{}]]")
    for text in FIXED_NUMBERS + BAD_NUMBERS:
        for sign in ("", "-"):
            for wrapper in wrappers:
                check(wrapper.replace("{{", "{").replace("}}", "}").replace("{}", sign + text))
                check(wrapper.replace("{{", "{").replace("}}", "}").replace("{}", sign + text).encode())
    for _ in range(60000):
        text = number_text(rng)
        check(text)
        check(f"[{text}]")
        check(f"[{text},{text}]")
        check(f'{{"n": {text}}}')
    # Each count of integer and fraction digits around the word steps and the 19-digit limit.
    for int_digits in range(1, 24):
        for frac_digits in range(0, 24):
            for lead in ("1", "9"):
                text = lead * int_digits + ("." + "7" * frac_digits if frac_digits else "")
                for tail in ("", "e0", "e-5", "E+10", "e300", "e-330"):
                    check(text + tail)
                    check(f"[{text}{tail},-{text}{tail}]")
                    check(f"[0.{'0' * frac_digits}{text}{tail}]")
    for exponent in range(-400, 400):
        for mantissa in ("1", "9", "1.5", "17976931348623157", "22250738585072014", "49406564584124654", "9007199254740993", "0.000001"):
            check(f"[{mantissa}e{exponent}, -{mantissa}E{exponent:+d}]")
    for _ in range(40000):
        value = random_double(rng)
        check(repr(value))
        check(f"[{value!r},{value:.17e},{value:.20e}]")
    # Truncated numbers at the end of the input, where the parser reads the NUL.
    for text in ("-", "1.", "1e", "1e+", "1e-", "0.", "-0", "-0.", "12345678901234567890", "12345678901234567890.", "1.1234567", "1.12345678"):
        for wrapper in ("{}", "[{}", '{{"a":{}', "[1,{}"):
            check(wrapper.replace("{{", "{").replace("{}", text))
            check(wrapper.replace("{{", "{").replace("{}", text).encode())


def check_strings(rng):
    for _ in range(40000):
        body = string_body(rng, bad=0.3)
        check(f'"{body}"')
        check(f'"{body}"'.encode("utf-8"))
        check(f'["{body}", "{body}"]')
        check(f'{{"{body}": "{body}", "k": 1}}')
    # Each escape and each \u class at each position of the 16-byte scan.
    pieces = ESCAPES + BAD_PIECES + ("\\u0041", "\\u00e9", "\\u20ac", "\\ud83d\\ude00", "\\uDBFF\\uDFFF", "\\ud800\\udc00", "é", "€", "😀",
                                     "\x7f", "\\u0000", "\\uFFFF", "\\uD7FF", "\\uE000", "\\ud83d\\ude00\\ud83d", "\\ud83d\\ud83d\\ude00")
    for piece in pieces:
        for before in (0, 1, 7, 8, 14, 15, 16, 17, 31, 32, 33):
            for after in (0, 1, 15, 16):
                body = "a" * before + piece + "b" * after
                check(f'"{body}"')
                check(f'"{body}"'.encode("utf-8"))
                check(f'"é{body}"')
                check(f'{{"{body}":0}}')
                check(f'"{body}')
    # Each prefix of a string that ends in each escape: the truncated forms.
    for piece in ("\\n", "\\u00e9", "\\ud83d\\ude00", "é", "€", "😀", "\\ud83d\\u0041", "\\udc00"):
        text = f'["x{piece}"]'.encode("utf-8")
        for cut in range(len(text) + 1):
            check(text[:cut])
            check(text[:cut] + b'"')
            check(text[:cut] + b'"]')
    # Text of each width, at each length around the 8-character steps of the decoder.
    for unit in ("a", "é", "ÿ", "Ā", "߿", "ࠀ", "日", "퟿", "", "￿", "𐀀", "😀", "\U0010ffff"):
        for length in tuple(range(0, 20)) + (31, 32, 33, 63, 64, 65, 200):
            check('"' + unit * length + '"')
            for other in ("a", "é", "日", "😀"):
                check('"' + other + unit * length + '"')
                check('"' + unit * length + other + '"')
                check('"' + "abcdefgh" * 2 + unit * length + other + "abcdefgh" + '"')
    # Invalid UTF-8: each lead byte with continuation bytes at the limits of each rule.
    limits = (0x00, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xFF)
    for lead in range(0x80, 0x100):
        for second in limits:
            for third in (0x7F, 0x80, 0xBF, 0xC0):
                for fourth in (0x7F, 0x80, 0xBF):
                    sequence = bytes((lead, second, third, fourth))
                    check(b'"' + sequence + b'"')
                    check(b'"abcdefgh' + sequence + b'xyz"')
        for sequence in (bytes((lead,)), bytes((lead, 0x80)), bytes((lead, 0x80, 0x80)), bytes((lead, 0xBF, 0xBF, 0xBF, 0xBF))):
            check(b'"' + sequence + b'"')
            check(b'"' + sequence)
            check(b'{"' + sequence + b'":1}')
            check(b'"\xe6\x97\xa5\xe6\x9c\xac' + sequence + b'"')
            check(b'"\\n' + sequence + b'"')
    for _ in range(30000):
        raw = bytes(rng.randrange(0, 256) for _ in range(rng.randrange(1, 9)))
        check(b'"' + raw + b'"')
        check(b'["a", "' + raw + b'", 1]')
        check(b'"\\t' + raw + b'"')
    for data in (b'"\xed\xa0\xbd\xed\xba\x80"', b'"\xc0\x80"', b'"\xe0\x80\x80"', b'"\xf0\x80\x80\x80"', b'"\xf4\x90\x80\x80"', b'"\xf8\x88\x80\x80\x80"'):
        check(data)
    for text in ('"\ud800"', '"\udcff"', '["😀"]', '{"\udc00": 1}'):
        check(text)  # a str with a surrogate has no UTF-8 form


def check_documents(rng, corpus):
    documents = []
    for _ in range(30000):
        text = document(rng)
        if each_form(text) and len(text) < 3000:
            documents.append(text.encode("utf-8"))
    print(f"  generated documents: 30000, of which {len(documents)} valid and short")
    for text in PREFIX_DOCUMENTS:
        data = text.encode("utf-8")
        assert each_form(text)
        for cut in range(len(data) + 1):
            check(data[:cut])
            check(data[cut:])
        documents.append(data)
    fixtures = sorted((ROOT / "tests" / "suite" / "data").rglob("*.json*"))
    for path in fixtures + [path for directory in corpus for path in sorted(Path(directory).glob("*.json"))]:
        data = path.read_bytes()
        if path.suffix == ".xz":
            data = lzma.decompress(data)
        check(data)
        check(bytearray(data))
        try:
            check(data.decode("utf-8"))
        except UnicodeDecodeError:
            pass
        if len(data) < 4000:
            documents.append(data)
    print(f"  fixtures: {len(fixtures)}")
    for _ in range(150000):
        check(mutate(rng, rng.choice(documents)))


# ---- loads(data, type=...) ----

@dataclass
class Plain:
    id: int
    name: str
    score: float = 1.5
    tags: list[str] = field(default_factory=list)
    note: Optional[str] = None


@dataclass(slots=True)
class Slotted:
    id: int
    name: str
    active: bool
    score: float
    tags: list[str]
    extra: dict[str, int] = field(default_factory=dict)
    child: Optional[Plain] = None
    anything: Any = None


@dataclass
class Node:
    value: int
    children: list["Node"] = field(default_factory=list)
    next: Optional["Node"] = None


@dataclass(slots=True)
class SlotNode:
    value: float
    left: Optional["SlotNode"] = None
    right: Optional["SlotNode"] = None
    named: dict[str, "SlotNode"] = field(default_factory=dict)


@dataclass
class Checked:
    low: int
    high: int
    span: int = field(init=False)
    label: str = field(init=False, default="none")

    def __post_init__(self):
        if self.low > self.high:
            raise ValueError(f"low {self.low} is more than high {self.high}")
        self.span = self.high - self.low


@dataclass(slots=True)
class SlotChecked:
    values: list[int]
    total: int = 0

    def __post_init__(self):
        self.total = sum(self.values)
        if self.total < 0:
            raise OverflowError("negative total")


@dataclass(slots=True)
class Partial:
    a: int
    unset: int = field(init=False)  # no default: the slot stays empty when the input has no value
    b: str = "b"
    c: list[int] = field(default_factory=list)


@dataclass(frozen=True)
class Frozen:
    x: int
    y: Any = None
    z: None = None


@dataclass
class Named:
    é: int
    名前: str
    plain: bool = False


def unlucky():
    raise RuntimeError("the factory failed")


@dataclass
class Fragile:
    a: int
    items: list[int] = field(default_factory=unlucky)


@dataclass
class Empty:
    pass


@dataclass(slots=True)
class Outer:
    plain: Plain
    slotted: Slotted
    nodes: list[Node]
    by_name: dict[str, Checked]
    maybe: Optional[list[Optional[Frozen]]] = None
    empty: Empty = field(default_factory=Empty)


# More than 512 fields: the seen-field bits do not fit in the inline words.
Wide = dataclasses.make_dataclass("Wide", [(f"f{index}", int, field(default=index)) for index in range(600)], slots=True)
WideRequired = dataclasses.make_dataclass("WideRequired", [(f"f{index}", int) for index in range(520)])

TYPES = (
    int, float, str, bool, None, Any, list, dict, Optional[int], Optional[str], list[int], list[float], list[str], list[bool], list[Any],
    list[None], dict[str, int], dict[str, Any], dict[str, str], list[Optional[str]], dict[str, list[Optional[float]]], list[list[int]],
    Plain, Slotted, Node, SlotNode, Checked, SlotChecked, Partial, Frozen, Named, Fragile, Empty, Outer, Wide, WideRequired, list[Plain],
    dict[str, Slotted], Optional[Node], list[Optional[SlotNode]], dict[str, dict[str, Plain]],
)
HINTS = {}


def typed_text(rng, tp, depth, budget, wrong=0.03):
    """A JSON value for the annotation `tp`, sometimes with a fault in it."""
    budget[0] -= 1
    if rng.random() < wrong:
        return value_text(rng, 6, budget, 0.05)
    if tp is Any:
        return value_text(rng, depth + 3, budget, 0)
    if tp is int:
        return rng.choice((str(rng.randrange(-100, 100)), str(rng.choice(EDGE_INTS)), number_text(rng), "1.0", "-0", "1e2"))
    if tp is float:
        return number_text(rng)
    if tp is str:
        return '"' + string_body(rng, 0.01) + '"'
    if tp is bool:
        return rng.choice(("true", "false"))
    if tp is None or tp is type(None):
        return "null"
    small = depth > 4 or budget[0] <= 0
    origin = typing.get_origin(tp)
    if origin is typing.Union:
        inner = next(member for member in typing.get_args(tp) if member is not type(None))
        return "null" if small or rng.random() < 0.3 else typed_text(rng, inner, depth, budget, wrong)
    if tp is list or origin is list:
        inner = (typing.get_args(tp) or (Any,))[0]
        size = 0 if small else rng.choice((0, 1, 2, 3, 5, 12))
        return "[" + ",".join(space(rng) + typed_text(rng, inner, depth + 1, budget, wrong) + space(rng) for _ in range(size)) + "]"
    if tp is dict or origin is dict:
        inner = (typing.get_args(tp) or (str, Any))[1]
        size = 0 if small else rng.choice((0, 1, 2, 3, 5))
        return "{" + ",".join(f'{space(rng)}"{key_text(rng)}"{space(rng)}:{typed_text(rng, inner, depth + 1, budget, wrong)}' for _ in range(size)) + "}"
    if tp not in HINTS:
        HINTS[tp] = typing.get_type_hints(tp)
    names = [f.name for f in dataclasses.fields(tp)]
    if len(names) > 100:
        names = rng.sample(names, rng.randrange(0, 12)) if rng.random() < 0.9 else names
    if rng.random() < 0.15:
        rng.shuffle(names)
    if names and rng.random() < 0.2:
        del names[rng.randrange(len(names))]
    if names and rng.random() < 0.05:
        names.insert(rng.randrange(len(names) + 1), rng.choice(names))
    items = []
    for name in names:
        value = typed_text(rng, HINTS[tp][name], depth + 1, budget, wrong)
        if rng.random() < 0.05:
            name = f"\\u{ord(name[0]):04x}" + name[1:]  # the key goes through the unescape path
        items.append(f'{space(rng)}"{name}"{space(rng)}:{space(rng)}{value}{space(rng)}')
        if rng.random() < 0.08:
            unknown = rng.choice(("unknown", "", "idx", "nam", "name2", "f", "f600", "é2", "\\u0000"))
            items.insert(rng.randrange(len(items) + 1), f'"{unknown}":{value_text(rng, 5, budget, 0.03)}')
    return "{" + ",".join(items) + (space(rng) if not items else "") + "}"


def check_typed(rng):
    for tp in (set[int], int | str, tuple, list[set], dict[int, str], Optional, bytes, 5, "int", typing.Union[int, str, None]):
        check("[1]", type=tp)
    check("[1, 2]", type=None)
    for text in ("", " ", "﻿1", "1 2", "[1,]", "nul"):
        for tp in TYPES:
            check(text, type=tp)
    # Each scalar type against each kind of token, with and without a container.
    tokens = ("1", "-1", "1.0", "1.5", "1e2", "-0", "-0.0", "18446744073709551615", "18446744073709551616", "1e400", "01", "-", '"s"', '"é"',
              '"\\ud800"', "true", "false", "null", "tru", "nul", "[]", "{}", "[1]", '{"a":1}', "[", "{", '"', "x", " 1 ", "\n\tnull")
    for tp in (int, float, str, bool, None, Any, Optional[int], Optional[float], Optional[str], Optional[bool], Optional[list[int]]):
        for token in tokens:
            check(token, type=tp)
            check(f"[{token}, {token}]", type=list[tp])
            check(f'{{"k": {token}, "": {token}}}', type=dict[str, tp])
            check(f"[[{token}]]", type=list[list[tp]])
            check(f'{{"x": {token}, "y": {token}}}', type=Frozen)
    # Dataclasses: complete, missing, extra, repeated and wrong fields.
    for tp, text in (
        (Plain, '{"id": 1, "name": "a", "score": 2, "tags": ["x", "y"], "note": "n"}'),
        (Plain, '{"name": "a", "id": 1}'),
        (Plain, '{"id": 1}'),
        (Plain, '{"name": "a"}'),
        (Plain, "{}"),
        (Plain, '{"id": 1, "name": "a", "id": 2, "name": "b", "extra": [1, {"deep": [null]}], "note": null}'),
        (Plain, '{"id": 1.5, "name": "a"}'),
        (Plain, '{"id": 1, "name": 2}'),
        (Plain, '{"id": 1, "name": "a", "tags": ["x", 1]}'),
        (Plain, '{"id": 1, "name": "a", "tags": null}'),
        (Plain, '{"\\u0069d": 1, "n\\u0061me": "a", "sc\\u006fre": 3}'),
        (Plain, '{"id": 1, "name": "a", "unknown": tru}'),
        (Plain, '{"id": 1, "name": "a",}'),
        (Plain, '{"id": 1 "name": "a"}'),
        (Plain, '{"id" 1}'),
        (Plain, '{id: 1}'),
        (Plain, '[{"id": 1, "name": "a"}]'),
        (Plain, '{"id": 1, "name": "a"} x'),
        (Slotted, '{"id": 1, "name": "a", "active": true, "score": 1, "tags": []}'),
        (Slotted, '{"id": 1, "name": "a", "active": true, "score": 1, "tags": [], "extra": {"a": 1, "b": 2}, "child": {"id": 2, "name": "c"}, "anything": [1, "x", {}]}'),
        (Slotted, '{"id": 1, "name": "a", "active": 1, "score": 1, "tags": []}'),
        (Slotted, '{"id": 1, "name": "a", "active": true, "score": "1", "tags": []}'),
        (Slotted, '{"id": 1, "name": "a", "active": true, "score": 1, "tags": [], "extra": {"a": 1.5}}'),
        (Slotted, '{"id": 1, "name": "a", "active": true, "score": 1, "tags": [], "child": {"id": 2}}'),
        (Slotted, '{"tags": [], "score": 1e400, "active": true, "name": "a", "id": 1}'),
        (Node, '{"value": 1, "children": [{"value": 2}, {"value": 3, "children": [{"value": 4, "next": {"value": 5}}]}], "next": null}'),
        (Node, '{"value": 1, "next": {"value": 2, "next": {"value": 3, "next": {"value": "4"}}}}'),
        (Node, '{"value": 1, "children": [{"value": 2}, {"children": []}]}'),
        (SlotNode, '{"value": 1, "left": {"value": 2.5}, "right": null, "named": {"a": {"value": 3}, "b": {"value": 4, "left": {"value": 5}}}}'),
        (Checked, '{"low": 1, "high": 5}'),
        (Checked, '{"low": 5, "high": 1}'),
        (Checked, '{"low": 1, "high": 5, "span": 100, "label": "set"}'),
        (Checked, '{"low": 1}'),
        (SlotChecked, '{"values": [1, 2, 3]}'),
        (SlotChecked, '{"values": [1, -2, -3], "total": 5}'),
        (Partial, '{"a": 1}'),
        (Partial, '{"a": 1, "unset": 2, "c": [3]}'),
        (Partial, '{"b": "x"}'),
        (Frozen, '{"x": 1, "y": {"a": [1, 2.5, "s", null]}, "z": null}'),
        (Frozen, '{"x": 1, "z": 0}'),
        (Named, '{"é": 1, "名前": "n", "plain": true}'),
        (Named, '{"\\u00e9": 1, "\\u540d\\u524d": "n"}'),
        (Named, '{"e": 1, "名前": "n"}'),
        (Named, '{"é": 1, "名": "n"}'),
        (Fragile, '{"a": 1, "items": [1, 2]}'),
        (Fragile, '{"a": 1}'),
        (Empty, "{}"),
        (Empty, '{"a": 1, "b": [2]}'),
        (Empty, "[]"),
        (Wide, "{}"),
        (Wide, '{"f599": -1, "f0": -2, "f300": -3, "f511": 1, "f512": 2, "f64": 3, "f63": 4}'),
        (Wide, '{"f599": 1.5}'),
        (WideRequired, "{" + ",".join(f'"f{index}": {index}' for index in range(520)) + "}"),
        (WideRequired, "{" + ",".join(f'"f{index}": {index}' for index in reversed(range(520))) + "}"),
        (WideRequired, "{" + ",".join(f'"f{index}": {index}' for index in range(519)) + "}"),
        (WideRequired, "{" + ",".join(f'"f{index}": {index}' for index in range(1, 520)) + "}"),
        (WideRequired, "{" + ",".join(f'"f{index}": {index}' for index in range(520) if index != 513) + "}"),
        (WideRequired, "{" + ",".join(f'"f{index}": {index}' for index in range(520)) + ', "f513": "x"}'),
    ):
        data = text.encode("utf-8")
        check(text, type=tp)
        check(data, type=tp)
        check(f"[{text}, {text}]", type=list[tp])
        check(f'{{"a": {text}, "b": {text}}}', type=dict[str, tp])
        check(text, type=Optional[tp])
        check(text)
        if len(data) < 400:
            for cut in range(len(data) + 1):
                check(data[:cut], type=tp)
            for _ in range(300):
                check(mutate(rng, data), type=tp)
    # Depth: recursive dataclasses and typed containers at the limit.
    for depth in (10, 1023, 1024, 1025):
        check('{"value":1,"next":' * depth + "null" + "}" * depth, type=Node)
        check('{"value":1,"children":[' * depth + "]}" * depth, type=Node)
        check('{"value":1,"left":' * depth + '{"value":2}' + "}" * depth, type=SlotNode)
        check('{"value":1,"next":' * depth, type=Node)
        check("[" * depth + "]" * depth, type=list)
        check("[" * depth + "]" * depth, type=Any)
    nested = list[int]
    for _ in range(30):
        nested = list[nested]
    check("[" * 31 + "1,2" + "]" * 31, type=nested)
    check("[" * 31 + "1.5" + "]" * 31, type=nested)
    check("[" * 30 + "1" + "]" * 30, type=nested)
    # Generated documents for each annotation, then the same documents mutated.
    for _ in range(6000):
        for tp in TYPES:
            text = typed_text(rng, tp, 0, [rng.choice((5, 30, 120))])
            check(text, type=tp)
            if rng.random() < 0.3:
                data = text.encode("utf-8")
                check(data, type=tp)
                check(mutate(rng, data), type=tp)
                check(mutate(rng, data), type=rng.choice(TYPES))
    # Documents with no relation to the annotation.
    for _ in range(4000):
        text = document(rng)
        for tp in rng.sample(TYPES, 6):
            check(text, type=tp)


def check_blocks():
    """Failed and repeated calls of the Rust build do not keep objects alive."""
    cases = [(text, {}) for text in ('["a", "b", {"k": [1.5, "é", [2, 3,', '{"a": [1, 2, "x"], "b": tru}', '["' + "x" * 300 + '", 1e400]',
                                     "[" + '"s",' * 600 + "]", '{"k": "\\ud800"}', "[" * 2000, '{"a":{"b":{"c":[1,2,{"d":"\xff\xfe"}]}}}')]
    cases += [(b'["abc", "\xe6\x97\xa5\xe6\x9c\xac", "\xff"]', {}), ('{"id": 1, "name": "a", "tags": ["x", 1]}', {"type": Plain}),
              ('{"id": 1, "name": "a", "active": true, "score": 1, "tags": ["t"], "child": {"id": 2}}', {"type": Slotted}),
              ('{"low": 5, "high": 1}', {"type": Checked}), ('{"a": 1}', {"type": Fragile}), ('{"f599": 1, "f1": "x"}', {"type": Wide}),
              ('{"value": 1, "children": [{"value": 2}, {"value": "3"}]}', {"type": Node}),
              ('{"id": 1, "name": "a", "tags": ["x", "y"], "unknown": {"z": [1, 2, 3]}}', {"type": Plain}),
              ('[{"key_a": 1, "key_b": [1.5, "s", null]}, {"key_a": 2, "key_b": []}]', {}),
              # Keys that the key cache does not hold, before a value that fails.
              ('{"kéy": tru}', {}), ('{"' + "k" * 70 + '": [1, x]}', {}), ('{"k\\n": nul}', {}), ('{"kéy" 1}', {}),
              ('{"a": {"kéy": 1.5}, "b": {"' + "k" * 70 + '": "x"}}', {"type": dict[str, dict[str, int]]})]

    def run(count):
        for _ in range(count):
            for data, options in cases:
                try:
                    rust.loads(data, **options)
                except Exception:
                    pass

    run(200)
    before = sys.getallocatedblocks()
    run(3000)
    growth = sys.getallocatedblocks() - before
    assert growth < 200, f"{growth} blocks stay allocated after {3000 * len(cases)} calls"
    print(f"blocks: {growth} more after {3000 * len(cases)} calls")


def main():
    rng = random.Random(20261209)
    sections = (
        ("structure", check_structure), ("keys", check_keys), ("numbers", lambda: check_numbers(rng)), ("strings", lambda: check_strings(rng)),
        ("documents", lambda: check_documents(rng, sys.argv[1:])), ("typed", lambda: check_typed(rng)),
    )
    for name, section in sections:
        start = checked
        section()
        print(f"{name}: {checked - start}")
    check_blocks()
    print(f"checked {checked}")
    print("ok")


if __name__ == "__main__":
    main()
