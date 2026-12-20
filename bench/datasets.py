#!/usr/bin/env python3
"""Fetch (and verify) or generate the benchmark datasets into ``bench/data``.

Real-world files are downloaded from a pinned commit and checked against
SHA-256 digests; synthetic files are generated from a fixed seed, so every
run benchmarks byte-identical inputs. Their digests are verified too (the
generator uses only deterministic stdlib facilities).
"""

from __future__ import annotations

import hashlib
import json
import os
import random
import string
import sys
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
DATA = os.path.join(HERE, "data")

NATIVEJSON = "https://raw.githubusercontent.com/miloyip/nativejson-benchmark/478d5727c2a4048e835a29c65adecc7d795360d5/data/"

REMOTE = {
    # name: (url, sha256)
    "twitter.json": (NATIVEJSON + "twitter.json", "a08b769f32b95f426cbc3abafcec65c1a19d3eb544d4ddf320eae142c99efc5d"),
    "citm_catalog.json": (NATIVEJSON + "citm_catalog.json", "a73e7a883f6ea8de113dff59702975e60119b4b58d451d518a929f31c92e2059"),
    "canada.json": (NATIVEJSON + "canada.json", "f83b3b354030d5dd58740c68ac4fecef64cb730a0d12a90362a7f23077f50d78"),
}

DESCRIPTIONS = {
    "twitter.json": "631 KB, real-world API response; many short strings, lots of non-ASCII (CJK)",
    "citm_catalog.json": "1.7 MB, real-world; many objects with repeated keys, integers, indentation whitespace",
    "canada.json": "2.2 MB, real-world GeoJSON; ~110k floats in nested arrays",
    "records.json": "synthetic, seed 1: 20k API-style records (ints, floats, short strings, bools, null, nested)",
    "unicode.json": "synthetic, seed 2: 2k objects with long non-ASCII strings (accents, CJK, emoji) and escapes",
    "small.json": "synthetic: one ~170 byte object; measures per-call overhead",
}


def _records(seed: int = 1, n: int = 20000):
    rng = random.Random(seed)
    words = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa"]
    out = []
    for i in range(n):
        out.append({
            "id": i,
            "uuid": "".join(rng.choice("0123456789abcdef") for _ in range(32)),
            "name": " ".join(rng.choice(words) for _ in range(rng.randint(1, 4))),
            "email": f"user{rng.randint(0, 10**6)}@example.com",
            "active": rng.random() < 0.5,
            "score": round(rng.uniform(-1000, 1000), rng.randint(0, 6)),
            "balance": rng.randint(-(10**9), 10**12),
            "tags": [rng.choice(words) for _ in range(rng.randint(0, 5))],
            "parent": None if rng.random() < 0.3 else rng.randint(0, i + 1),
            "location": {"lat": rng.uniform(-90, 90), "lon": rng.uniform(-180, 180)},
        })
    return out


def _unicode(seed: int = 2, n: int = 2000):
    rng = random.Random(seed)
    alphabets = [
        "äöüßéèêàçñøåæ",
        "".join(chr(c) for c in range(0x4E00, 0x4E00 + 400)),  # CJK
        "".join(chr(c) for c in range(0x0400, 0x0450)),  # Cyrillic
        "😀😃😄😁😆😅😂🤣🥲☺️😊😇🙂🙃😉😌😍🥰😘",
        string.ascii_letters + "     \n\t\"\\/",
    ]
    out = []
    for i in range(n):
        out.append({
            "id": i,
            "title": "".join(rng.choice(rng.choice(alphabets)) for _ in range(rng.randint(5, 40))),
            "body": "".join(rng.choice(rng.choice(alphabets)) for _ in range(rng.randint(50, 400))),
            "lang": rng.choice(["de", "zh", "ru", "en", "emoji"]),
        })
    return out


def _small():
    return {"id": 12345, "name": "esjson", "tags": ["fast", "safe"], "price": 9.99, "stock": None,
            "active": True, "dims": {"w": 10, "h": 20.5}, "note": "a short string"}


# Size classes (bytes): documents of the same kind at every size, in finer
# steps for small documents, where per-call costs dominate.
SIZE_CLASSES = [16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 65536, 262144, 1048576, 4194304]


def size_name(n: int) -> str:
    """Dataset name of a size class, e.g. ``size-512B.json``, ``size-4KiB.json``."""
    for unit, scale in (("MiB", 1 << 20), ("KiB", 1 << 10)):
        if n >= scale and n % scale == 0:
            return f"size-{n // scale}{unit}.json"
    return f"size-{n}B.json"


def _sized_record(rng: random.Random, i: int) -> dict:
    """An API-style record, short members first (so that the smallest
    documents are a few of them)."""
    words = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa"]
    return {
        "id": i,
        "ok": rng.random() < 0.5,
        "score": round(rng.uniform(-1000, 1000), rng.randint(0, 6)),
        "name": " ".join(rng.choice(words) for _ in range(rng.randint(1, 3))),
        "parent": None if rng.random() < 0.3 else rng.randint(0, i + 1),
        "tags": [rng.choice(words) for _ in range(rng.randint(0, 4))],
        "location": {"lat": round(rng.uniform(-90, 90), 6), "lon": round(rng.uniform(-180, 180), 6)},
        "balance": rng.randint(-(10**9), 10**12),
        "email": f"user{rng.randint(0, 10**6)}@example.com",
        "uuid": "".join(rng.choice("0123456789abcdef") for _ in range(32)),
    }


def _sized(target: int):
    """The largest document of its kind that is at most `target` bytes long
    (stdlib defaults): below 1 KiB one object with the first members of
    records, from 1 KiB on ``{"data": [record, ...]}``."""
    rng = random.Random(3)
    if target < 1024:
        doc: dict = {}
        i = 0
        while True:
            for k, v in _sized_record(rng, i).items():
                key = k if i == 0 else f"{k}{i}"
                if doc and len(json.dumps({**doc, key: v})) > target:
                    return doc
                doc[key] = v
            i += 1
    items: list = []
    size = len(json.dumps({"data": []}))
    while True:
        rec = _sized_record(rng, len(items))
        n = len(json.dumps(rec)) + (2 if items else 0)
        if items and size + n > target:
            return {"data": items}
        items.append(rec)
        size += n


SYNTHETIC = {
    # name: (generator, serialization kwargs, sha256)
    "records.json": (_records, {}, "dce6f9096a0706cd11749868337f8024a00f792908889472710f6404242cfa42"),
    "unicode.json": (_unicode, {"ensure_ascii": False}, "c7b5b0cc30ba95f1b85dd5c78e53a08e6070ec943e1b69e250444e16f1c27dc5"),
    "small.json": (_small, {}, "dd5ab2faf7e4a91d8c4e363941156befd534c944c66cc552fbf7892713d53ab3"),
}
SIZE_DIGESTS = {
    "size-16B.json": "185a8cbb8c375e09a7d8ee25fcc42ed29cdeec8fcd5a608f326418ce399e62fb",
    "size-32B.json": "fcb23ed4c9bff562155fe997a4b0b689c7ebd881bee6c7526d7718a0908e5731",
    "size-64B.json": "b5aa7288138333e8cfc90103710ba50ec07dcbd271f4535aa37d1dd108884660",
    "size-128B.json": "bf0e2c4b7ec34f2c7e9fe294cf871ee9193613cbce3533645a5717f2a0341c06",
    "size-256B.json": "b6a078ebe260cf22cde3449776c2a84e049a8cdb0061301df9068ca3bfeedc71",
    "size-512B.json": "dac7c0980b6428e6145939a3705c139eb0dcfad26cd71e97bf0931df2dea6905",
    "size-1KiB.json": "823486d4367d070cffc283ccc6d66edace5dd913e060016ce7fd5d303cf029c7",
    "size-2KiB.json": "c2f6f12f110a2d61cc7307627f7f275207c77f48b6b1f7a08bf337cd35c46322",
    "size-4KiB.json": "42d59aaf3a21ee02a4bb592f33be29362fe1c1e6099e0130682429ee4a251ad9",
    "size-8KiB.json": "09d8aa9d1dea946d178110bdc96aae4109f81467a662c9ecfd93d2261a898ff9",
    "size-16KiB.json": "f592ee3e9ba0d635dcbe6b3d88cabc7dcbea6c90737f5b685a08d41416949409",
    "size-64KiB.json": "57afddd9934578b13844df2349200e8467957ba69aec3dd33fa4bef3dd7e6d63",
    "size-256KiB.json": "3cfb291772b467eef469d6370e6ff9a0ce35b1a30a2c449228e77c4103ba7001",
    "size-1MiB.json": "853ec85fafc21e2ef89d1f0aafb4a559356e6c0d56230b9fe7f49a1302989acd",
    "size-4MiB.json": "2748ac1ff2a655884d87f15fd8e9317ae355b89eb843ff58ff75f446dc4e3a07",
}
# Not part of the default run (bench/run.py --datasets sizes).
SIZES = {size_name(n): (lambda n=n: _sized(n), {}, SIZE_DIGESTS[size_name(n)]) for n in SIZE_CLASSES}

ALL = list(REMOTE) + list(SYNTHETIC)


def sha256(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def ensure(verbose: bool = True, update_digests: bool = False) -> dict[str, str]:
    os.makedirs(DATA, exist_ok=True)
    paths = {}
    for name, (url, digest) in REMOTE.items():
        path = os.path.join(DATA, name)
        if not os.path.exists(path) or sha256(path) != digest:
            if verbose:
                print(f"fetching {name}", file=sys.stderr)
            with urllib.request.urlopen(url, timeout=60) as r:
                data = r.read()
            if hashlib.sha256(data).hexdigest() != digest:
                raise SystemExit(f"checksum mismatch for {name}")
            with open(path, "wb") as f:
                f.write(data)
        paths[name] = path
    for name, (gen, kw, digest) in {**SYNTHETIC, **SIZES}.items():
        path = os.path.join(DATA, name)
        if not os.path.exists(path) or (digest and sha256(path) != digest):
            text = json.dumps(gen(), **kw)
            with open(path, "w", encoding="utf-8") as f:
                f.write(text)
        actual = sha256(path)
        if digest and actual != digest:
            msg = f"synthetic dataset {name} has digest {actual}, expected {digest}"
            if not update_digests:
                raise SystemExit(msg + " (run with --update-digests after reviewing generator changes)")
            print(msg, file=sys.stderr)
        paths[name] = path
    return paths


if __name__ == "__main__":
    upd = "--update-digests" in sys.argv
    for name, path in ensure(update_digests=upd).items():
        print(f"{name:20} {os.path.getsize(path):>10} bytes  sha256={sha256(path)}")
