#!/usr/bin/env python3
"""Check built wheels before they are published.

Every wheel must be tagged py3-none-<platform> and contain the Python package,
the license files and exactly one shared library: the one for its platform,
built for its CPU architecture. A wheel without the library would install and
then silently fall back to the stdlib, so this check guards each release.

    scripts/check_wheel.py DIR_OR_WHEEL...   # exit status 1 on any problem
"""

from __future__ import annotations

import os
import struct
import sys
import zipfile

PYTHON_FILES = ("esjson/__init__.py", "esjson/__init__.pyi", "esjson/_native.py", "esjson/py.typed")
LICENSES = ("LICENSE-MIT", "LICENSE-APACHE")

# (platform tag prefix, library name, binary format)
PLATFORMS = (
    ("manylinux", "esjson/libesjson.so", "elf"),
    ("musllinux", "esjson/libesjson.so", "elf"),
    ("linux", "esjson/libesjson.so", "elf"),
    ("macosx", "esjson/libesjson.dylib", "macho"),
    ("win", "esjson/esjson.dll", "pe"),
)
LIBRARIES = {lib for _, lib, _ in PLATFORMS}

# Machine identifiers per architecture suffix of the platform tag.
ELF_MACHINE = {"x86_64": 62, "aarch64": 183}
MACHO_CPU = {"x86_64": 0x01000007, "arm64": 0x0100000C}
PE_MACHINE = {"amd64": 0x8664, "arm64": 0xAA64}


def binary_arch(data: bytes, fmt: str) -> int | None:
    """Machine id from an ELF, thin Mach-O or PE header (None if unreadable)."""
    if fmt == "elf" and data[:4] == b"\x7fELF" and len(data) >= 20:
        order = "<" if data[5] == 1 else ">"
        return struct.unpack_from(order + "H", data, 18)[0]
    if fmt == "macho" and data[:4] == b"\xcf\xfa\xed\xfe" and len(data) >= 8:  # MH_MAGIC_64, little endian
        return struct.unpack_from("<I", data, 4)[0]
    if fmt == "pe" and data[:2] == b"MZ" and len(data) >= 0x40:
        pe = struct.unpack_from("<I", data, 0x3C)[0]
        if data[pe : pe + 4] == b"PE\0\0" and len(data) >= pe + 6:
            return struct.unpack_from("<H", data, pe + 4)[0]
    return None


def check(path: str) -> list[str]:
    name = os.path.basename(path)
    parts = name[: -len(".whl")].split("-")
    if len(parts) != 5:
        return [f"{name}: unexpected file name"]
    dist, _version, python, abi, platform = parts
    errors: list[str] = []
    if dist != "esjson" or python != "py3" or abi != "none":
        errors.append(f"{name}: expected esjson-<version>-py3-none-<platform>.whl")
    if platform == "any":
        return [*errors, f"{name}: pure wheel; it must contain the native library"]

    plat = platform.split(".")[0]
    match = next(((lib, fmt) for prefix, lib, fmt in PLATFORMS if plat.startswith(prefix)), None)
    if match is None:
        return [*errors, f"{name}: unknown platform {plat}"]
    library, fmt = match

    with zipfile.ZipFile(path) as zf:
        names = set(zf.namelist())
        for f in PYTHON_FILES:
            if f not in names:
                errors.append(f"{name}: missing {f}")
        for lic in LICENSES:
            if not any(n.endswith(".dist-info/licenses/" + lic) for n in names):
                errors.append(f"{name}: missing license file {lic}")
        others = sorted((LIBRARIES - {library}) & names)
        if others:
            errors.append(f"{name}: contains libraries of other platforms: {', '.join(others)}")
        if library not in names:
            return [*errors, f"{name}: missing the shared library {library}"]
        data = zf.read(library)

    machines = {"elf": ELF_MACHINE, "macho": MACHO_CPU, "pe": PE_MACHINE}[fmt]
    expected = next((m for arch, m in machines.items() if plat.endswith("_" + arch)), None)
    actual = binary_arch(data, fmt)
    if actual is None:
        errors.append(f"{name}: {library} is not a 64-bit {fmt} binary")
    elif expected is None:
        errors.append(f"{name}: no known architecture in {plat}")
    elif actual != expected:
        errors.append(f"{name}: {library} is built for machine {actual:#x}, the tag needs {expected:#x}")
    return errors


def main(argv: list[str]) -> int:
    wheels: list[str] = []
    for arg in argv:
        if os.path.isdir(arg):
            wheels += sorted(os.path.join(arg, f) for f in os.listdir(arg) if f.endswith(".whl"))
        else:
            wheels.append(arg)
    if not wheels:
        print("no wheels found", file=sys.stderr)
        return 1
    errors = [e for w in wheels for e in check(w)]
    for e in errors:
        print(e, file=sys.stderr)
    for w in wheels:
        print(("FAIL " if any(e.startswith(os.path.basename(w) + ":") for e in errors) else "ok   ") + w)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
