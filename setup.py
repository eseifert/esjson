"""Build hook: compiles libesjson with cargo and ships it inside the package.

The shared library does not link against libpython (the CPython API is handed
to it at import time through ctypes), so one wheel per platform serves every
supported CPython version: the wheel is tagged ``py3-none-<platform>``.

Environment variables:
  ESJSON_CARGO        cargo executable (default: "cargo")
  ESJSON_CARGO_FLAGS  extra flags, e.g. "--target aarch64-apple-darwin"
  ESJSON_PREBUILT     path to an already built libesjson to package instead
"""

import os
import re
import shlex
import shutil
import subprocess
import sys

from setuptools import Distribution, setup
from setuptools.command.build_py import build_py

try:
    from setuptools.command.bdist_wheel import bdist_wheel
except ImportError:  # setuptools < 70
    from wheel.bdist_wheel import bdist_wheel

ROOT = os.path.dirname(os.path.abspath(__file__))
REPOSITORY = "https://github.com/eseifert/esjson"


def long_description() -> str:
    """README.md with repository-relative links made absolute.

    PyPI shows the README as the project page but cannot resolve relative
    links. They point at the release tag, so the page matches the release.
    """
    with open(os.path.join(ROOT, "pyproject.toml"), encoding="utf-8") as f:
        version = re.search(r'^version = "([^"]+)"', f.read(), re.MULTILINE).group(1)
    with open(os.path.join(ROOT, "README.md"), encoding="utf-8") as f:
        text = f.read()
    return re.sub(r"\]\((?![a-z]+:|#)([^)\s]+)\)", rf"]({REPOSITORY}/blob/v{version}/\1)", text)


def library_name() -> str:
    if sys.platform == "win32":
        return "esjson.dll"
    if sys.platform == "darwin":
        return "libesjson.dylib"
    return "libesjson.so"


class BuildPyWithRust(build_py):
    def run(self):
        super().run()
        prebuilt = os.environ.get("ESJSON_PREBUILT")
        if prebuilt:
            src = prebuilt
        else:
            cargo = os.environ.get("ESJSON_CARGO", "cargo")
            flags = shlex.split(os.environ.get("ESJSON_CARGO_FLAGS", ""))
            cmd = [cargo, "build", "--release", "--locked", "-p", "esjson-capi", *flags]
            self.announce("running " + " ".join(cmd), level=2)
            subprocess.run(cmd, cwd=ROOT, check=True)
            target_dir = os.path.join(ROOT, "target")
            triple = next((flags[i + 1] for i, f in enumerate(flags[:-1]) if f == "--target"), None)
            src = os.path.join(target_dir, *(filter(None, [triple])), "release", library_name())
        dst = os.path.join(self.build_lib, "esjson", library_name())
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copyfile(src, dst)


class PlatformWheel(bdist_wheel):
    def finalize_options(self):
        super().finalize_options()
        self.root_is_pure = False

    def get_tag(self):
        _, _, plat = super().get_tag()
        return "py3", "none", plat


class BinaryDistribution(Distribution):
    """Contains a native library: install into platlib, not purelib."""

    def has_ext_modules(self):
        return True


setup(
    long_description=long_description(),
    long_description_content_type="text/markdown",
    distclass=BinaryDistribution,
    cmdclass={"build_py": BuildPyWithRust, "bdist_wheel": PlatformWheel},
)
