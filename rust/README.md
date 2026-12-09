# yjson in Rust (in progress)

This crate ports the yjson serializer from Mojo to Rust, one writer at a time. It builds a
separate module, `yjson_rs`, so the two serializers can be compared in one process. The
Mojo build stays the shipped one until the port covers the full API.

## Status

`yjson_rs.dumps(obj)` writes `dict`, `list`, `tuple`, `str`, `int`, `float`, `bool` and
`None`, and subclasses of `str` and `int`, with the default options. It gives the same
bytes and the same errors as `yjson.dumps`.

Not ported yet:

- The Mojo float writer. The `zmij` crate formats floats, with the same output.
- The batched writers for lists of numbers.
- Options, `default`, dataclasses, `datetime`, `UUID`, `Enum`, NumPy and `Fragment`.
- `dumps_socket` and `loads`.

## Build and check

```bash
PYTHON=.venv-bench/bin/python rust/build.sh   # -> build/yjson_rs.cpython-313-x86_64-linux-gnu.so
.venv-bench/bin/python tests/check_rust.py    # the same bytes and errors as yjson.dumps
taskset -c 2 .venv-bench/bin/python bench/bench_rust.py
```

`build.rs` compiles `src/layout_probe.c` with the headers of the target interpreter, as
`build.sh` does for Mojo. The module checks the offsets against live objects at import.
An x86-64 build uses AVX2 for the string scan. Other targets use a scalar scan for now.
