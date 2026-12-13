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


SYNTHETIC = {
    # name: (generator, serialization kwargs, sha256)
    "records.json": (_records, {}, "dce6f9096a0706cd11749868337f8024a00f792908889472710f6404242cfa42"),
    "unicode.json": (_unicode, {"ensure_ascii": False}, "c7b5b0cc30ba95f1b85dd5c78e53a08e6070ec943e1b69e250444e16f1c27dc5"),
    "small.json": (_small, {}, "dd5ab2faf7e4a91d8c4e363941156befd534c944c66cc552fbf7892713d53ab3"),
}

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
    for name, (gen, kw, digest) in SYNTHETIC.items():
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
