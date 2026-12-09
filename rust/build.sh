#!/usr/bin/env bash
# Builds yjson from the Rust and C sources for one CPython: build/rust/yjson<EXT_SUFFIX>.
# $PYTHON selects the interpreter, as in ../build.sh. The output is in its own
# directory, so it does not replace a Mojo build in build/.
set -euo pipefail
cd "$(dirname "$0")"
PYTHON_BIN="${PYTHON:-../.venv-bench/bin/python}"
if [ ! -x "$PYTHON_BIN" ]; then PYTHON_BIN="${PYTHON:-python3}"; fi
PYTHON_BIN="$(command -v "$PYTHON_BIN")"
EXT_SUFFIX="$("$PYTHON_BIN" -c 'import sysconfig; print(sysconfig.get_config_var("EXT_SUFFIX"))')"
PYO3_PYTHON="$PYTHON_BIN" cargo build --release
mkdir -p ../build/rust
cp target/release/libyjson.so "../build/rust/yjson$EXT_SUFFIX"
cp ../src/_yjson_support.py ../src/yjson.pyi ../build/rust/
echo "built build/rust/yjson$EXT_SUFFIX"
