#!/usr/bin/env bash
# Builds yjson from the Rust and C sources for one CPython: build/rust/yjson<EXT_SUFFIX>.
# $PYTHON selects the interpreter, as in ../build.sh. The output is in its own
# directory, so it does not replace a Mojo build in build/.
set -euo pipefail
# $PYTHON may be a path relative to the directory of the caller.
# The path keeps its symlinks: the link of a virtual environment selects that environment.
case "${PYTHON:-}" in
    "") ;;
    */*) PYTHON_BIN="$(cd "$(dirname "$PYTHON")" && pwd)/$(basename "$PYTHON")" ;;
    *) PYTHON_BIN="$(command -v "$PYTHON")" ;;
esac
cd "$(dirname "$0")"
if [ -z "${PYTHON_BIN:-}" ]; then
    PYTHON_BIN="$(command -v ../.venv-bench/bin/python || command -v python3)"
fi
EXT_SUFFIX="$("$PYTHON_BIN" -c 'import sysconfig; print(sysconfig.get_config_var("EXT_SUFFIX"))')"
PYO3_PYTHON="$PYTHON_BIN" cargo build --release
mkdir -p ../build/rust
cp target/release/libyjson.so "../build/rust/yjson$EXT_SUFFIX"
cp ../src/_yjson_support.py ../src/yjson.pyi ../build/rust/
echo "built build/rust/yjson$EXT_SUFFIX"
