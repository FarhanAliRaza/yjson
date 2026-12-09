"""Loads two builds of yjson in one process: the Rust build and a Mojo build.

`rust` is build/rust/yjson<EXT_SUFFIX>, from rust/build.sh. `mojo` is the yjson
that `import yjson` finds: build/yjson<EXT_SUFFIX> from build.sh, or else the
installed wheel. The Mojo build must load first.

YJSON_RUST_DIR selects a different directory for the Rust build, for example
a build for a different target CPU.
"""
import importlib.machinery
import importlib.util
import os
import sys
import sysconfig
from pathlib import Path

BUILD = Path(__file__).resolve().parents[1] / "build"

sys.path.insert(0, str(BUILD))
import yjson as mojo

del sys.modules["yjson"]
_path = Path(os.environ.get("YJSON_RUST_DIR", BUILD / "rust")) / f"yjson{sysconfig.get_config_var('EXT_SUFFIX')}"
sys.path.insert(0, str(_path.parent))  # the _yjson_support.py next to it
_loader = importlib.machinery.ExtensionFileLoader("yjson", str(_path))
rust = importlib.util.module_from_spec(importlib.util.spec_from_file_location("yjson", str(_path), loader=_loader))
_loader.exec_module(rust)
sys.path.pop(0)
assert rust.__file__ != mojo.__file__, "one build loaded twice"
