"""Checks that the key cache of loads never gives a wrong key.

The cache finds its slot with a hash of the key bytes. A hash can collide, so
the cache must compare the bytes too. A cache that trusts the hash lets one
key replace another: CVE-2026-111182 and its group in orjson. This check
builds keys with the same 64-bit hash as a cached key, and keys that share a
slot, and compares each result with the `json` module.
"""
import dataclasses
import json
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "build"))
import yjson

M = 2**64 - 1
C = 0xFF51AFD7ED558CCD
C_INV = pow(C, -1, 2**64)


def mix(h, w):
    h = ((h ^ w) * C) & M
    return h ^ (h >> 29)


def unmix(h):
    """The value of (h_before ^ w) that mix() turns into h."""
    x = h
    for _ in range(3):  # invert h ^= h >> 29
        x = h ^ (x >> 29)
    return (x * C_INV) & M


def key_hash(b):
    """Port of key_hash of rust/src/decoder.rs and src/decoder_api.c."""
    h = 0x9E3779B97F4A7C15 ^ len(b)
    i = 0
    while len(b) - i >= 8:
        h = mix(h, int.from_bytes(b[i:i + 8], "little"))
        i += 8
    if i < len(b):
        h = mix(h, int.from_bytes(b[i:], "little"))
    return h ^ (h >> 32)


PLAIN = bytes(c for c in range(0x20, 0x7F) if c not in (0x22, 0x5C))


def collide(target, rng):
    """A different 16-byte ASCII key with the same 64-bit key_hash as the 16-byte key `target`."""
    assert len(target) == 16
    h0 = 0x9E3779B97F4A7C15 ^ 16
    state = mix(mix(h0, int.from_bytes(target[:8], "little")), int.from_bytes(target[8:], "little"))
    want = unmix(state)  # h1 ^ w2
    while True:
        first = bytes(rng.choice(PLAIN) for _ in range(8))
        w2 = (mix(h0, int.from_bytes(first, "little")) ^ want).to_bytes(8, "little")
        if all(c in PLAIN for c in w2) and first + w2 != target:
            return first + w2


@dataclasses.dataclass
class Claims:
    is_administrator: bool = False
    name: str = ""


def run():
    rng = random.Random(20261210)
    checked = 0

    # 1. The two examples of the Trail of Bits report on orjson (2026-12-10).
    yjson.loads(b'{"admin":false}')
    assert yjson.loads(b'{"group:tkim2bobgfja6gmln7n":true}') == {"group:tkim2bobgfja6gmln7n": True}
    payload = json.dumps({"admin": False, "group:tkim2bobgfja6gmln7n": True}).encode()
    assert yjson.loads(payload) == json.loads(payload)
    checked += 2

    # 2. Keys with the same 64-bit hash as a cached key: the attack of the report, built for this hash.
    for target in (b"is_administrator", b"permission_level", b"account_verified"):
        for _ in range(40):
            other = collide(target, rng)
            assert key_hash(other) == key_hash(target) and other != target
            t, o = target.decode(), other.decode()
            for first, second in ((t, o), (o, t)):
                yjson.loads(json.dumps({first: False}))  # the cache now holds `first`
                assert yjson.loads(json.dumps({second: True})) == {second: True}, (first, second)
                doc = json.dumps({first: False, second: True, "x": {second: 1, first: 2}})
                assert yjson.loads(doc) == json.loads(doc), doc
                checked += 2
            if target == b"is_administrator":
                # loads(type=...): a colliding unknown key must not set the field.
                got = yjson.loads(json.dumps({o: True, "name": "n"}), type=Claims)
                assert got == Claims(False, "n"), (o, got)
                got = yjson.loads(json.dumps({"name": "n", o: True, t: False}), type=Claims)
                assert got == Claims(False, "n"), (o, got)
                checked += 2

    # 3. Keys that share a cache slot and differ in one byte, at each length and position.
    for length in range(1, 66):
        base = bytes(rng.choice(PLAIN) for _ in range(length))
        for position in range(length):
            for c in PLAIN:
                other = base[:position] + bytes([c]) + base[position + 1:]
                if other == base:
                    continue
                same_slot = (key_hash(other) & 2047) == (key_hash(base) & 2047)
                if same_slot or c == PLAIN[0]:
                    a, b = base.decode(), other.decode()
                    yjson.loads(json.dumps({a: 1, "z": 0}))
                    doc = json.dumps({b: 2, "z": 0, a: 3})
                    assert yjson.loads(doc) == json.loads(doc), (a, b)
                    checked += 1

    # 4. More distinct keys than slots, in a new order each time: collisions, evictions, wrong predictions.
    keys = ["".join(chr(rng.choice(PLAIN)) for _ in range(rng.randrange(0, 70))) for _ in range(9000)]
    keys += [k[:-1] + "!" for k in keys[:2000] if k] + [k + k for k in keys[:500]]
    for _ in range(400):
        picked = rng.sample(keys, rng.randrange(1, 400))
        doc = json.dumps([{k: i} for i, k in enumerate(picked)] + [dict.fromkeys(picked, None)])
        assert yjson.loads(doc) == json.loads(doc)
        checked += 1
    print(f"ok ({checked} checks)")


run()
