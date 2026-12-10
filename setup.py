"""Build glue for pyproject.toml: builds the extension module through build.sh.

Everything declarative is in pyproject.toml. This file only tells setuptools
how to make the `yjson` extension module. cargo builds it from the Rust
sources of rust/ and the C sources of src/. The build needs `cargo` on PATH.
"""

import os
import shutil
import subprocess
import sys
import sysconfig
from pathlib import Path

from setuptools import Extension, setup
from setuptools.command.build_ext import build_ext

ROOT = Path(__file__).resolve().parent
SOURCES = [
    "rust/src/lib.rs",
    "rust/src/ser.rs",
    "rust/src/float.rs",
    "rust/src/float_tables.rs",
    "rust/src/decoder.rs",
    "src/python_api.c",
    "src/decoder_api.c",
    "src/decoder_powers.c",
    "src/layout_probe.c",
]
DEPENDS = [
    "build.sh",
    "rust/build.rs",
    "rust/Cargo.toml",
    "rust/Cargo.lock",
    "rust/.cargo/config.toml",
    "src/decoder_api.h",
    "src/decoder_powers.h",
]


class CargoBuildExt(build_ext):
    """Runs build.sh for the interpreter that does the build and collects its outputs."""

    def build_extension(self, ext: Extension) -> None:
        if shutil.which("cargo") is None:
            raise RuntimeError(
                "cargo was not found on PATH; install a Rust toolchain (https://rustup.rs) to build yjson from source"
            )
        env = dict(os.environ, PYTHON=sys.executable)
        subprocess.run(["bash", str(ROOT / "build.sh")], check=True, cwd=ROOT, env=env)

        suffix = sysconfig.get_config_var("EXT_SUFFIX")
        built = ROOT / "build" / f"{ext.name}{suffix}"
        if not built.is_file():
            raise RuntimeError(f"build.sh did not produce {built}")
        target = Path(self.get_ext_fullpath(ext.name))
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(built, target)
        # The stub sits next to the extension module so type checkers find it.
        shutil.copy2(ROOT / "src" / "yjson.pyi", target.parent / "yjson.pyi")


setup(
    ext_modules=[Extension("yjson", sources=SOURCES, depends=DEPENDS)],
    cmdclass={"build_ext": CargoBuildExt},
)
