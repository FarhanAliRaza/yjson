# yjson in Rust

This crate builds the module `yjson` from Rust and the C binding in `../src`. It replaces the
two Mojo sources: `src/yjson.mojo` (the serializer) and `src/decoder.mojo` (the parser). The
C files stay as they are. The Mojo build is still the released one.

## Status

The serializer is complete: `dumps` and `dumps_socket` give the same bytes and the same
errors as the Mojo build. The parser is not in this crate yet: `loads` raises
`NotImplementedError`, and `tests/check_rust_loads.py` and `bench/bench_rust_loads.py` come
with it.

## Layout

| File | Contents |
| --- | --- |
| `build.rs` | Runs `src/layout_probe.c` for the target interpreter and writes the offsets to `layout.rs`. Compiles `python_api.c`, `decoder_api.c` and `decoder_powers.c`. |
| `src/lib.rs` | `PyInit_yjson` and `yjson_encode`: the option bits select one writer. |
| `src/ser.rs` | The writers: strings, integers, lists, dicts, dataclasses, `datetime`, `UUID`, NumPy, and the option walker. |
| `src/float.rs` | The float writers (binary64, binary32, binary16) and the float batches. |
| `src/float_tables.rs` | The power-of-ten tables, copied from the Mojo source. |
| `src/decoder.rs` | The parser: `yjson_mojo_init`, `yjson_mojo_loads_typed`, `yjson_mojo_destroy`. |

The Rust code gives the C code the symbols that the Mojo code gave. The C code owns the
Python binding: arguments, callbacks, errors, `Fragment`, and the plans for dataclasses and
`loads(type=...)`.

A `const` parameter replaces each `comptime` parameter of the Mojo source. `NONSTR`, `SORT`,
`SOCKET` and `INDENT` select OPT_NON_STR_KEYS, OPT_SORT_KEYS, `dumps_socket` and OPT_INDENT_2.
The compiler builds one writer for each combination that `yjson_encode` uses.

## Build and check

```bash
PYTHON=.venv-bench/bin/python rust/build.sh   # -> build/rust/yjson.cpython-313-x86_64-linux-gnu.so
```

The output is in `build/rust`, so a Mojo build in `build/` stays. To run a test file of the
repository on the Rust build, put `build/rust` on the module path:

```bash
PYTHONPATH=build/rust .venv-bench/bin/python tests/check_features.py
PYTHONPATH=build/rust .venv-bench/bin/python tests/check_correctness.py
PYTHONPATH=build/rust .venv-bench/bin/python -m pytest tests/suite
```

`tests/side_by_side.py` loads the Mojo build and the Rust build in one process. These files
use it:

```bash
.venv-bench/bin/python tests/check_rust.py          # dumps: the same bytes and errors
.venv-bench/bin/python tests/check_rust_loads.py    # loads: the same objects and errors
taskset -c 2 .venv-bench/bin/python bench/bench_rust.py
taskset -c 2 .venv-bench/bin/python bench/bench_rust_loads.py
```

`YJSON_RUST_DIR` selects a different directory for the Rust build.

## Targets

`.cargo/config.toml` sets `target-cpu=x86-64-v3` for x86-64 Linux, as `build.sh` does for
Mojo. With AVX2 the string scan, the float layout and the numeric batches use vector code.

Without AVX2 the crate uses portable code: a scalar string scan, the `zmij` crate for
binary64, and one number at a time in place of a batch. The output is the same. To build
this form on x86-64, run cargo from the repository root, where the config file does not
apply:

```bash
PYO3_PYTHON=.venv-bench/bin/python cargo build --release --manifest-path rust/Cargo.toml
```

No other architecture has a test run yet.

## Lint

```bash
cd rust && cargo fmt --check && cargo clippy --release
```
