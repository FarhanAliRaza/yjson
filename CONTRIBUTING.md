# Contributing to yjson

This guide covers building yjson from source, running the tests and benchmarks, and
publishing a release.

## Requirements

- x86-64 Linux with an AVX2 CPU
- CPython 3.11–3.15 (default GIL build) with its headers, and a C compiler
- [uv](https://docs.astral.sh/uv/)
- A Rust toolchain with `cargo` ([rustup](https://rustup.rs)), stable channel

## Building

`build.sh` compiles the extension for one interpreter: `$PYTHON` if set, otherwise
`.venv-bench/bin/python` if it exists, otherwise `python3`.

```bash
uv venv --python 3.13 .venv-bench
uv pip install --python .venv-bench/bin/python orjson numpy
./build.sh                     # -> build/yjson.cpython-313-x86_64-linux-gnu.so
PYTHON=python3.14 ./build.sh   # -> build/yjson.cpython-314-x86_64-linux-gnu.so
```

Each build carries its interpreter's extension suffix, so builds for several versions
coexist in `build/`. The tests, examples and benchmarks import from `build/` ahead of any
installed wheel; elsewhere, add `build/` to `PYTHONPATH`. The build copies the stdlib-only
helper `_yjson_support.py` next to the `.so`, and the two must stay together.

The Rust writers read CPython object fields directly. `rust/build.rs` probes their offsets
from the target interpreter's headers with `src/layout_probe.c` and passes them to both
compilers; the C shim re-checks them with `_Static_assert`, and the module verifies them
against live objects at import. Across 3.11–3.15 the layouts differ little: 3.11 has a
longer `str` header and stores an `int`'s sign and size in `ob_size` (handled by a
compile-time variant), and 3.14 added a cached hash to tuples.

| Variable | Effect |
| --- | --- |
| `PYTHON` | Interpreter to build for. |
| `CC` | C compiler for the files of `src/` (`cc` by default). |
| `RUSTFLAGS` | Replaces the flags of `rust/.cargo/config.toml`, which set `target-cpu=x86-64-v3` (AVX2). |

`build.sh` runs cargo in `rust/` and copies the result to `build/`. Do not run two builds at
the same time: they share `rust/target`. The module links only `libc` and `libgcc_s`.

| File | Contents |
| --- | --- |
| `rust/build.rs` | Runs `src/layout_probe.c` for the target interpreter and writes the offsets to `layout.rs`. Compiles `python_api.c`, `decoder_api.c` and `decoder_powers.c`. |
| `rust/src/lib.rs` | `PyInit_yjson` and `yjson_encode`: the option bits select one writer. |
| `rust/src/ser.rs` | The writers: strings, integers, lists, dicts, dataclasses, `datetime`, `UUID`, NumPy, and the option walker. |
| `rust/src/float.rs` | The float writers (binary64, binary32, binary16) and the float batches. |
| `rust/src/float_tables.rs` | The power-of-ten tables of the float writer. |
| `rust/src/decoder.rs` | The parser: `yjson_parser_init`, `yjson_parser_loads`, `yjson_parser_loads_typed`, `yjson_parser_destroy`. |
| `src/*.c` | The Python binding: arguments, callbacks, errors, `Fragment`, and the plans for dataclasses and `loads(type=...)`. |

A `const` parameter of a writer selects one variant at compile time. `NONSTR`, `SORT`,
`SOCKET` and `INDENT` select `OPT_NON_STR_KEYS`, `OPT_SORT_KEYS`, `dumps_socket` and
`OPT_INDENT_2`. The compiler builds one writer for each combination that `yjson_encode` uses.

With AVX2 the string scan, the float layout and the numeric batches use vector code. Without
AVX2 the crate uses portable code: a scalar string scan, the `zmij` crate for binary64, and
one number at a time in place of a batch. The output is the same. To build this form on
x86-64, give cargo empty flags:

```bash
RUSTFLAGS= PYTHON=.venv-bench/bin/python ./build.sh
```

No architecture other than x86-64 has a test run yet.

Run the lint before a commit. CI runs the same commands:

```bash
cd rust && cargo fmt --check && PYO3_PYTHON=../.venv-bench/bin/python cargo clippy --release -- -D warnings
```

## Testing

```bash
python3 tools/fetch_corpus.py   # downloads the simdjson-data corpus to build/jsonexamples
.venv-bench/bin/python tests/check_features.py
.venv-bench/bin/python tests/check_correctness.py build/jsonexamples
.venv-bench/bin/python examples/usage.py
```

`check_features.py` checks options, types, callbacks and decoding against orjson.
`check_correctness.py` compares the output with orjson's byte for byte, on generated floats,
integers and strings and, when given, on the corpus. `check_loads.py` compares `loads` with
`orjson.loads` on the corpus, the suite's fixtures, generated numbers, strings and mutated
documents, and checks the float parser against `float()` on random doubles and on halfway
points between adjacent doubles:

```bash
.venv-bench/bin/python tests/check_loads.py build/jsonexamples
.venv-bench/bin/python tests/check_decoder.py
```

`check_typed_loads.py` covers `loads(type=...)`: dataclasses with and without slots, frozen
and recursive ones, defaults and factories, `__post_init__`, containers, `Optional`, every
error, and memory use:

```bash
.venv-bench/bin/python tests/check_typed_loads.py
```

`check_key_cache.py` and `check_mutation.py` are the memory safety checks. The first one gives
`loads` keys that have the same hash as a cached key, and keys that share a cache slot. Each
result must be equal to the result of the `json` module. The second one changes a list or a
dict from Python code that runs inside `dumps`: a `tzinfo`, an enum `value` property,
`__getattribute__`, `default` and `classify`. Each case runs in its own process with the debug
allocator of CPython. A crash or a wrong key is a failure:

```bash
.venv-bench/bin/python tests/check_key_cache.py
.venv-bench/bin/python tests/check_mutation.py
```

`tests/suite/` holds orjson 3.12.0's own test suite, run against yjson (see
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)):

```bash
uv pip install --python .venv-bench/bin/python -r tests/suite/requirements.txt
.venv-bench/bin/python -m pytest tests/suite
```

Each test runs in a forked child, so a crash fails that test instead of ending the run. The
five intended differences (tests of `NaN`/`Infinity` output) are strict expected failures in
`tests/suite/conftest.py`: any other failure, or one of the five starting to pass, fails the
run.

To build and test every supported version:

```bash
for v in 3.11 3.12 3.13 3.14 3.15; do
  uv venv --python $v .venv-py$v
  uv pip install --python .venv-py$v/bin/python orjson numpy
  PYTHON=.venv-py$v/bin/python ./build.sh
  .venv-py$v/bin/python tests/check_correctness.py build/jsonexamples
  .venv-py$v/bin/python tests/check_features.py
done
```

## Benchmarks

Build first and fetch the corpus. Every script compares against orjson;
`bench_all_libraries.py` also needs msgspec, ujson, python-rapidjson and simplejson.

| Script | Measures |
| --- | --- |
| `bench/bench_paired.py CORPUS` | Each corpus document. The reference method. |
| `bench/bench_loads.py CORPUS` | `loads` on each corpus document; `--json` adds `json` and msgspec. |
| `bench/bench_typed.py` | `loads(type=...)` into dataclasses against msgspec's typed decoders and building by hand. |
| `bench/bench_shapes.py` | Synthetic payloads that each isolate one code path. |
| `bench/bench_features.py` | Options and feature paths. |
| `bench/bench_types.py` | Per-item cost of `datetime`, `UUID`, dataclasses, `Enum` and other types. |
| `bench/bench_numpy.py` | NumPy arrays, also against `json.dumps(a.tolist())`. |
| `bench/bench_all_libraries.py CORPUS` | msgspec, ujson, python-rapidjson, `json` and simplejson as well. |
| `bench/bench_regression.py` | The current build against a baseline build in `build/baseline/`. |
| `bench/c_decoder/` | The former production C parser, built separately as a benchmark baseline. |

`bench_paired.py` checks that both libraries produce the same output, warms them up,
calibrates a common batch size of at least 10 ms, and alternates their order across 40
pairs. It reports the median time per call and the median and quartiles of the orjson/yjson
time ratio; values above 1 mean yjson is faster. `--cpu N` pins the process to one logical
CPU, `--micro` adds small payloads, and `--output FILE` saves every sample with environment
metadata. The corpus downloader records the source revision and SHA-256 hashes in
`build/jsonexamples/manifest.json.txt`.

```bash
.venv-bench/bin/python bench/bench_paired.py build/jsonexamples --cpu 2 --micro \
    --output build/paired.json
```

Recorded results, with the hardware and method behind them, are in
[`bench/results/README.md`](bench/results/README.md).

## Packaging

`pyproject.toml` holds the package metadata. `setup.py` only tells setuptools to compile the
extension through `build.sh`, so `uv build` and `pip install .` work with cargo on `PATH`.
The `test` and `wheel` dependency groups are pinned in `uv.lock`, and the Rust crates in
`rust/Cargo.lock`.

```bash
uv build --sdist
uv build --wheel --python 3.13 --out-dir dist dist/yjson-*.tar.gz
UV_PROJECT_ENVIRONMENT=.venv-tools uv sync --only-group wheel   # auditwheel, patchelf
PATH="$PWD/.venv-tools/bin:$PATH" auditwheel repair --disable-isa-ext-check \
    --wheel-dir wheelhouse dist/*.whl
```

`auditwheel repair` checks the libraries that the extension links and sets the manylinux
tag. The tag comes from the newest glibc symbol that the build uses. The wheel has no
bundled library. `--disable-isa-ext-check` is required because the extension targets
x86-64-v3 by design.

## Continuous integration

[`.github/workflows/ci.yml`](.github/workflows/ci.yml) runs on every push to `main` and on
every pull request. It builds the sdist, builds and repairs one wheel per CPython version
from that sdist, and installs each wheel into a clean environment. Against each installed
wheel it runs `check_features.py`, `check_decoder.py`, `check_typed_loads.py`, `check_key_cache.py`,
`check_mutation.py`, `examples/usage.py`, orjson's
test suite, and `check_correctness.py` and `check_loads.py` on the corpus. A separate job
benchmarks against orjson on CPython 3.13 and writes the tables to the run summary; shared
runners are noisy, so it never fails the build.

The `lint` job runs `cargo fmt --check` and `cargo clippy` on the crate.

## Releasing

1. Bump `version` in `pyproject.toml` and commit.
2. Tag the commit and push the tag:

   ```bash
   git tag vX.Y.Z && git push origin vX.Y.Z
   ```

When the tag matches the version in `pyproject.toml`, CI publishes the sdist and wheels to
PyPI through [trusted publishing](https://docs.pypi.org/trusted-publishers/) from the
`pypi` GitHub environment, so no API token is stored.

## Project layout

| Path | Contents |
| --- | --- |
| `rust/` | The Rust crate: the encoder (`ser.rs`, `float.rs`), the `loads` parser (`decoder.rs`) and module initialization (`lib.rs`). See *Building*. |
| `src/python_api.c` | C shim: entry points, layout checks, and conversions of less common types. |
| `src/decoder_api.c`, `src/decoder_api.h` | CPython binding, annotation plan construction, and Python object hooks for the parser. |
| `src/decoder_powers.c`, `src/decoder_powers.h` | Power-of-five table and accessor; generated by `tools/powers_of_five.py`. |
| `src/_yjson_support.py` | Stdlib-only helper: option constants, `Fragment`, `JSONDecodeError`, fallback conversions, and the description of annotations for `loads(type=...)`. |
| `src/layout_probe.c` | Prints the CPython object and typed-plan offsets that `rust/build.rs` passes to both compilers. |
| `src/yjson.pyi` | Type stubs. |
| `tests/` | Feature and correctness checks, and orjson's test suite in `tests/suite/`. |
| `bench/` | Benchmarks, with recorded results in `bench/results/`. |
| `tools/` | Corpus downloader, the Python reference implementations and power-of-ten table used to validate the float core, and the generator of the parser's power-of-five table. |

## Implementation notes

[`docs/decoder-notes.md`](docs/decoder-notes.md) records what was learned building the
decoder: where decoding time goes, which techniques paid off and which did not, the encoder's
page-fault fix, and how to measure without being fooled by the allocator. They are from the
time of the C and Mojo parsers, which the Rust parser replaced.

### Serializer

- **Object access.** The writers read CPython object layouts directly (type pointers, list
  and tuple items, compact ints, float bits, str data), call the C API through
  `extern "C"` functions only where needed, and write straight into a `bytes` object.
- **Floats.** Żmij's shortest round-trip core (one 64×128-bit multiplication), SSE BCD digit
  conversion and `pshufb` decimal-point insertion, and 4-float batches. `float32` and
  `float16` use Żmij's binary32 variant.
- **Integers.** An itoap-style writer, and 4-at-a-time SIMD batches using Żmij's
  16-bit-lane digit trick.
- **Strings.** Compact-ASCII and cached UTF-8 access, as in orjson, and a 64-byte SIMD
  escape scan with a page-safe 32-byte masked tail.
- **Dicts.** Entries are read straight from the key table (split tables fall back to
  `PyDict_Next`), repeated key objects reuse their escaped bytes, and `true`, `false`, `{}`
  and `[]` values are written inline. Sorted and non-`str` keys are snapshotted as native
  records and sorted with an inlined insertion sort and quicksort; `int`, `float`, `bool` and
  `None` keys become text without creating Python strings.
- **Lists.** 4-wide SIMD batches for ints and floats. Short leaf lists of scalars, such as
  coordinate pairs, are written in place without a nested call.
- **Other types.** `date`, `time`, naive and UTC `datetime` values, `UUID`s, and int and str
  subclasses such as `IntEnum` are written from their object layouts. Other time zones get
  their offset through the C shim, `Enum` members are read from `_value_`, dataclass
  instances from their `__dict__` when they have one, and NumPy arrays from their buffers.
- **Options.** `OPT_INDENT_2` is a compile-time variant of the compact writers, and sorting
  and non-`str` keys use the native records above. `OPT_STRICT_INTEGER` and
  `OPT_PASSTHROUGH_SUBCLASS` use a generic traversal that checks every value.
- **Output buffer.** The `bytes` result grows by doubling. Once it reaches 1 MB it keeps its
  allocation and only has its size set, as orjson's does; shrinking it in place left glibc
  mapping fresh pages on every call for large documents.

The measurements behind these choices are recorded in
[`bench/results/README.md`](bench/results/README.md).

### Parser

- **Structure.** A recursive-descent parser in `rust/src/decoder.rs`, independent of the
  serializer. Strings and runs of whitespace are scanned 16 bytes at a time with SSE2; plain
  ASCII strings are copied, and anything else goes through CPython's UTF-8 decoder, which
  also validates it.
- **Keys.** Recently seen object keys are cached, so repeated keys share one `str` and its
  hash. Since objects of one shape list their keys in the same order, each key is first
  compared with the one that followed the previous key last time, and only a miss hashes.
- **Numbers.** Integer digits take one unrolled step each, and fraction digits are taken
  eight at a time first where a word of digits is available; numbers of 20 or more digits
  are scanned eight digits at a time and converted afterwards. Arrays of numbers take a loop
  of their own without per-value dispatch. Floats take Clinger's exact path, then
  Eisel-Lemire with a 128-bit power-of-five table generated by `tools/powers_of_five.py`, and
  CPython's `strtod` beyond 19 significant digits.
- **Typed decoding.** Each annotation is compiled once into a cached plan. Dataclass keys are
  compared with the field expected next and hashed only on a miss; instances are allocated
  directly and their fields stored in place.
