"""Checks dumps when a callback changes the data that dumps is writing.

A `tzinfo`, an enum `value` property, `__getattribute__`, `default` and
`classify` are Python code that runs inside `dumps`. Each case changes a
container from that code. A correct answer is the right output or an error.
A crash or a wrong key is a failure.

The parent runs each case in a child process, so a crash fails one case only.
The debug allocator of CPython fills freed memory, which makes a read of a
freed object visible.
"""
import dataclasses
import datetime
import enum
import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "build"))
import yjson

OPT_NON_STR_KEYS, OPT_SORT_KEYS, OPT_INDENT_2, OPT_PASSTHROUGH_DATACLASS, OPT_STRICT_INTEGER = 4, 32, 1, 2048, 64
HOOK = [None]


def fire():
    """Runs the change of the current case once."""
    hook, HOOK[0] = HOOK[0], None
    if hook:
        hook()


class Zone(datetime.tzinfo):
    def utcoffset(self, dt):
        fire()
        return datetime.timedelta(0)

    def tzname(self, dt):
        return "UTC"

    def dst(self, dt):
        return None


class Color(enum.Enum):
    RED = 1

    @property
    def value(self):
        fire()
        return 1


@dataclasses.dataclass(slots=True)
class Watched:
    x: int = 1

    def __getattribute__(self, name):
        fire()
        return object.__getattribute__(self, name)


class Plain:
    @property
    def x(self):
        fire()
        return 1


class Other:
    pass


def default(o):
    fire()
    return 1


def fresh(i, length=24):
    return "".join(["k", str(i).rjust(length - 1, "0")])  # a new str object each call, not interned


def triggers():
    """name -> (object whose serialization runs fire(), dumps function)"""
    return {
        "tz": (datetime.datetime(2020, 1, 1, tzinfo=Zone()), lambda v, o=0: yjson.dumps(v, option=o)),
        "enum": (Color.RED, lambda v, o=0: yjson.dumps(v, option=o)),
        "getattribute": (Watched(), lambda v, o=0: yjson.dumps(v, option=o)),
        "default": (Other(), lambda v, o=0: yjson.dumps(v, default=default, option=o)),
        "default_dc": (Watched(), lambda v, o=0: yjson.dumps(v, default=default, option=o | OPT_PASSTHROUGH_DATACLASS)),
        "classify_attr": (Plain(), lambda v, o=0: yjson.dumps_socket(v, classify=lambda t: ("x",) if t is Plain else None)),
        "classify_call": (Other(), lambda v, o=0: yjson.dumps_socket(v, classify=lambda t: default if t is Other else None)),
        "socket_default": (Other(), lambda v, o=0: yjson.dumps_socket(v, default=default)),
    }


def stale_other_dict(trigger, option):
    """A callback frees the only key of a dict that is already written, then fills a later dict with new keys."""
    obj, dumps = triggers()[trigger]
    first, later = {fresh(1): 1}, {}
    key_text = next(iter(first))
    data = [first, obj, later, {"n": [first, later]}]

    def hook():
        first.clear()
        for i in range(3000):
            later[fresh(100 + i)] = i

    HOOK[0] = hook
    out = json.loads(dumps(data, option))
    assert HOOK[0] is None, "the trigger did not run"
    assert out[0] == {key_text: 1}, out[0]
    assert out[2] == later, "a later dict has a wrong key"
    assert out[3] == {"n": [{}, later]}, "nested copy has a wrong key"


def stale_same_dict(trigger, option):
    """A callback replaces a written key of the dict that is being written. An error is a correct answer."""
    obj, dumps = triggers()[trigger]
    d = {fresh(1): 1, fresh(2): 2, "t": obj, "pad1": 0, "pad2": 0}

    def hook():
        for i in (1, 2):
            del d[fresh(i)]
        for i in (3, 4):
            d[fresh(i)] = i

    HOOK[0] = hook
    try:
        raw = dumps(d, option)
    except Exception as exc:
        assert type(exc).__name__ in ("JSONEncodeError", "TypeError"), exc
        return
    pairs = json.loads(raw, object_pairs_hook=list)
    names = [k for k, _ in pairs]
    assert len(set(names)) == len(names), f"duplicate key in output: {names}"
    for name, value in pairs:
        if name.startswith("k"):
            assert int(name[1:]) == value, f"key {name} written for value {value}"


def shrink_list(trigger, option):
    obj, dumps = triggers()[trigger]
    data = [obj] + [fresh(i) for i in range(50)]
    HOOK[0] = data.clear
    try:
        dumps(data, option)
    except Exception as exc:
        assert type(exc).__name__ in ("JSONEncodeError", "TypeError"), exc


def grow_list(trigger, option):
    obj, dumps = triggers()[trigger]
    data = [obj] + [fresh(i) for i in range(50)]
    HOOK[0] = lambda: data.extend(fresh(i) for i in range(5000))
    try:
        dumps(data, option)
    except Exception as exc:
        assert type(exc).__name__ in ("JSONEncodeError", "TypeError"), exc


def drop_parent_list(trigger, option):
    """A callback drops the list that is being written from its only owner."""
    obj, dumps = triggers()[trigger]
    outer = [[obj] + [fresh(i) for i in range(50)], 1]
    HOOK[0] = lambda: outer.__setitem__(0, None)
    try:
        dumps(outer, option)
    except Exception as exc:
        assert type(exc).__name__ in ("JSONEncodeError", "TypeError"), exc


def drop_parent_dict(trigger, option):
    obj, dumps = triggers()[trigger]
    outer = {"a": {"t": obj, **{fresh(i): i for i in range(50)}}, "b": 1}
    HOOK[0] = lambda: outer.__setitem__("a", None)
    try:
        dumps(outer, option)
    except Exception as exc:
        assert type(exc).__name__ in ("JSONEncodeError", "TypeError"), exc


def clear_dict(trigger, option):
    obj, dumps = triggers()[trigger]
    d = {"t": obj, **{fresh(i): i for i in range(50)}}
    HOOK[0] = d.clear
    try:
        dumps(d, option)
    except Exception as exc:
        assert type(exc).__name__ in ("JSONEncodeError", "TypeError"), exc


def nonstr_key(trigger, option):
    """A key that is not a str runs Python while the C code reads the dict."""
    if trigger not in ("tz", "enum"):
        return
    obj, dumps = triggers()[trigger]
    d = {fresh(1): 1, obj: 2, **{fresh(i): i for i in range(3, 60)}}
    HOOK[0] = lambda: (d.clear(), [d.__setitem__(fresh(1000 + i), i) for i in range(3000)])
    try:
        yjson.dumps(d, option=option | OPT_NON_STR_KEYS)
    except Exception as exc:
        assert type(exc).__name__ in ("JSONEncodeError", "TypeError", "RuntimeError"), exc


def nonstr_key_same_size(trigger, option):
    """As nonstr_key, but the dict gets the same number of new entries: its new key table can have the old address."""
    if trigger not in ("tz", "enum"):
        return
    obj, dumps = triggers()[trigger]
    d = {obj: 0, **{fresh(i): i for i in range(1, 6)}}

    def hook():
        d.clear()
        for i in range(6):
            d[fresh(100 + i)] = 100 + i

    HOOK[0] = hook
    try:
        raw = yjson.dumps(d, option=option | OPT_NON_STR_KEYS)
    except Exception as exc:
        assert type(exc).__name__ in ("JSONEncodeError", "TypeError", "RuntimeError"), exc
        return
    for name, value in json.loads(raw).items():
        if name.startswith("k"):
            assert int(name[1:]) == value, f"key {name} written for value {value}"


CASES = [stale_other_dict, stale_same_dict, shrink_list, grow_list, drop_parent_list, drop_parent_dict, clear_dict,
         nonstr_key, nonstr_key_same_size]
OPTIONS = {"plain": 0, "sort": OPT_SORT_KEYS, "indent": OPT_INDENT_2, "nonstr": OPT_NON_STR_KEYS,
           "strict": OPT_STRICT_INTEGER, "strict_indent": OPT_STRICT_INTEGER | OPT_INDENT_2}
TRIGGERS = ("tz", "enum", "getattribute", "default", "default_dc", "classify_attr", "classify_call", "socket_default")

if len(sys.argv) > 1:
    case = {c.__name__: c for c in CASES}[sys.argv[1]]
    for option in OPTIONS.values() if not sys.argv[2].startswith(("classify", "socket")) else (0,):
        case(sys.argv[2], option)
else:
    environment = dict(os.environ, PYTHONMALLOC="debug", PYTHONFAULTHANDLER="1")
    failures = 0
    for case in CASES:
        for trigger in TRIGGERS:
            run = subprocess.run([sys.executable, __file__, case.__name__, trigger], capture_output=True, text=True,
                                 env=environment)
            if run.returncode != 0:
                failures += 1
                lines = [line for line in run.stderr.strip().splitlines() if line.strip()]
                print(f"FAIL {case.__name__} {trigger}: exit code {run.returncode}: {lines[-1] if lines else ''}")
    if failures:
        raise SystemExit(f"{failures} of {len(CASES) * len(TRIGGERS)} cases failed")
    print(f"ok ({len(CASES) * len(TRIGGERS)} cases)")
