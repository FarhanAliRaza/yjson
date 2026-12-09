#!/usr/bin/env bash
# Builds the Rust port for one CPython: build/yjson_rs<EXT_SUFFIX>.
# $PYTHON selects the interpreter, as in ../build.sh.
set -euo pipefail
cd "$(dirname "$0")"
PYTHON_BIN="${PYTHON:-../.venv-bench/bin/python}"
if [ ! -x "$PYTHON_BIN" ]; then PYTHON_BIN="${PYTHON:-python3}"; fi
PYTHON_BIN="$(command -v "$PYTHON_BIN")"
EXT_SUFFIX="$("$PYTHON_BIN" -c 'import sysconfig; print(sysconfig.get_config_var("EXT_SUFFIX"))')"
PYO3_PYTHON="$PYTHON_BIN" cargo build --release
mkdir -p ../build
cp target/release/libyjson_rs.so "../build/yjson_rs$EXT_SUFFIX"
echo "built build/yjson_rs$EXT_SUFFIX"
