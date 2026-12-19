"""yjson vs orjson, msgspec and the pydantic stack (correctness first, then speed).

pydantic parses JSON with jiter and serializes with pydantic_core.to_json. This script
times those two functions against yjson.loads and yjson.dumps on the corpus files.

    pip install orjson msgspec jiter pydantic-core
    python bench/bench_pydantic.py path/to/jsonexamples [rounds] [results.json]

Each library runs for at least 25 ms per round. The order of the libraries rotates each
round, and the per-call time is the median over the rounds. Outputs are checked equal
before timing. Results depend on the machine: compare ratios, not milliseconds."""
import gc
import json
import math
import os
import statistics
import sys
import time

import jiter
import msgspec
import orjson
import pydantic_core

import yjson

BATCH_SECONDS = 0.025
ENCODERS = {
    "yjson": yjson.dumps,
    "orjson": orjson.dumps,
    "msgspec": msgspec.json.Encoder().encode,
    "pydantic": pydantic_core.to_json,
}
DECODERS = {
    "yjson": yjson.loads,
    "orjson": orjson.loads,
    "msgspec": msgspec.json.Decoder().decode,
    "jiter": jiter.from_json,
}


def ms_per_call(fn, arg):
    gc.collect()
    gc.disable()
    try:
        fn(arg)
        calls = 0
        start = now = time.perf_counter()
        while now - start < BATCH_SECONDS:
            fn(arg)
            calls += 1
            now = time.perf_counter()
        return (now - start) / calls * 1000
    finally:
        gc.enable()


def rotated(items, round_index):
    shift = round_index % len(items)
    return items[shift:] + items[:shift]


def main():
    corpus = sys.argv[1]
    rounds = int(sys.argv[2]) if len(sys.argv) > 2 else 12
    names = sorted(f[:-5] for f in os.listdir(corpus) if f.endswith(".json"))
    results = {}
    for name in names:
        with open(os.path.join(corpus, name + ".json"), "rb") as f:
            raw = f.read()
        obj = orjson.loads(raw)
        for lib, decode in DECODERS.items():
            assert decode(raw) == obj, (name, lib)
        for lib, encode in ENCODERS.items():
            assert orjson.loads(encode(obj)) == obj, (name, lib)
        samples = {"encode": {lib: [] for lib in ENCODERS}, "decode": {lib: [] for lib in DECODERS}}
        for r in range(rounds):
            for lib, encode in rotated(list(ENCODERS.items()), r):
                samples["encode"][lib].append(ms_per_call(encode, obj))
            for lib, decode in rotated(list(DECODERS.items()), r):
                samples["decode"][lib].append(ms_per_call(decode, raw))
        results[name] = {
            "bytes": len(raw),
            "encode": {lib: statistics.median(v) for lib, v in samples["encode"].items()},
            "decode": {lib: statistics.median(v) for lib, v in samples["decode"].items()},
        }
        enc, dec = results[name]["encode"], results[name]["decode"]
        print(f"{name:16s} {len(raw) / 1024:6.0f} KB  dumps ms "
              + " ".join(f"{lib} {enc[lib]:.3f}" for lib in ENCODERS)
              + "  |  loads ms " + " ".join(f"{lib} {dec[lib]:.3f}" for lib in DECODERS), flush=True)
    for kind, libs in (("encode", ENCODERS), ("decode", DECODERS)):
        for lib in libs:
            ratio = math.exp(sum(math.log(results[n][kind]["orjson"] / results[n][kind][lib]) for n in names) / len(names))
            print(f"geomean {kind} {lib:8s} {ratio:.2f}x of orjson")
    if len(sys.argv) > 3:
        with open(sys.argv[3], "w") as f:
            json.dump(results, f, indent=1)


if __name__ == "__main__":
    main()
