#!/usr/bin/env bash
# Builds yjson for one CPython (3.11 - 3.15, default GIL build).
# Needs a Rust toolchain (cargo) and a C compiler.
# $PYTHON selects the interpreter. The output is build/yjson<EXT_SUFFIX>
# (for example yjson.cpython-313-x86_64-linux-gnu.so), so builds for several
# interpreters can be side by side in build/. Do not run two builds at the
# same time: they share rust/target.
# rust/.cargo/config.toml sets the target CPU (x86-64-v3 = AVX2). The build
# only runs on CPUs with those features. RUSTFLAGS replaces that setting.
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
    PYTHON_BIN="$(command -v "$PWD/.venv-bench/bin/python" || command -v python3)"
fi
EXT_SUFFIX="$("$PYTHON_BIN" - <<'PY'
import sys, sysconfig
if not (3, 11) <= sys.version_info[:2] <= (3, 15):
    sys.exit(f"yjson supports CPython 3.11 through 3.15, not {sys.version.split()[0]}")
if sysconfig.get_config_var("Py_GIL_DISABLED"):
    sys.exit("yjson does not support free-threaded CPython builds")
print(sysconfig.get_config_var("EXT_SUFFIX"))
PY
)"
# cargo runs in rust/, where .cargo/config.toml is. build.rs compiles the C
# files of src/ and reads the object layout of this interpreter.
(cd rust && PYO3_PYTHON="$PYTHON_BIN" cargo build --release --locked)
mkdir -p build
cp rust/target/release/libyjson.so "build/yjson$EXT_SUFFIX"
cp src/_yjson_support.py src/yjson.pyi build/
echo "built build/yjson$EXT_SUFFIX"
