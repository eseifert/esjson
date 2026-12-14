# Contributing to esjson

Thanks for helping! Security issues: please follow [SECURITY.md](SECURITY.md) instead of opening an issue.

## Development setup

Requirements: Rust (stable, MSRV 1.85), Python ≥ 3.10, and optionally [uv](https://docs.astral.sh/uv/), a nightly toolchain (fuzzing, Miri) and a C compiler (C API tests).

```sh
cargo build --release                       # target/release/libesjson.{so,dylib,dll}
uv venv .venv && uv pip install -p .venv pytest hypothesis
.venv/bin/python -m pytest                  # uses python/ + target/release automatically
```

In a source checkout, `import esjson` (with `python/` on `sys.path`) finds the library in `target/release` (or `target/debug`).

## Checks (all run in CI)

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo +nightly miri test -p esjson-core
tests/c/run.sh                              # C API under ASan + UBSan
scripts/check_prose.py                      # docs style
scripts/release.py check                    # versions agree (build and lock files, README), CHANGELOG.md in order
uvx zizmor --persona=pedantic .github/      # GitHub Actions security (set GH_TOKEN for online audits)
python -m pytest                            # differential tests vs. the stdlib
python tests/cpython/run_test_json.py       # CPython's own test_json suite against esjson
(cd fuzz && cargo +nightly fuzz run parse -- -max_total_time=60)
python bench/instructions.py BASE.so HEAD.so  # pull requests: instructions per call vs. the base (Cachegrind, fails above +2%)
```

Run the Python tests on several interpreters when you touch behaviour that differs between CPython versions (`uv python install 3.10 ... 3.15 3.14t`).

## Standards

* **Compatibility first.** Any behaviour visible from Python must match the stdlib of the running interpreter. Add a differential test (`check_loads`/`check_dumps` fixtures) for every case you touch.
* **No `unsafe` in `esjson-core`.** In `esjson-capi`, every `unsafe` block needs a `// SAFETY:` comment explaining why it is sound.
* **Performance claims need numbers**: run `bench/run.py` (or `bench/perf_stat.sh` for instruction counts) before and after, and quote them in the pull request. Changes that promise less than about 5%, or that touch the hottest code (number and string parsing, the encoder's item loops), are compared over several code layouts with `bench/layouts.py`, on an AMD and an Intel machine: instructions must not grow without a reason, and cycles must not get worse beyond the spread between layouts ([docs/benchmarks.md](docs/benchmarks.md#comparing-two-versions-over-several-layouts)).
* **Docs travel with code**: update `README.md`, `docs/` and `CHANGELOG.md` in the same commit as the change they describe.
* **One line per paragraph**: in Markdown files and commit message bodies, write every paragraph and list item as a single line (no hard wrapping); `scripts/check_prose.py --fix` reformats files and CI checks them.
* **Hardened workflows**: changes to `.github/` must pass zizmor without findings; pin actions to commit SHAs with a matching version comment and grant jobs only the permissions they need.
* **Short changelog entries**: every `CHANGELOG.md` entry is shorter than 200 characters; split larger changes into several entries.

## Commits and pull requests

* Keep commits small and focused, so that each can be reviewed on its own; every commit should build and pass the tests.
* Commit messages: an imperative summary line (≤ 72 characters, e.g. `dumps: write exact scalars from borrowed references`), a blank line, and a body explaining *why*.
* Pull requests describe the change, its compatibility and security impact, and the benchmark results if performance is affected.

Releases are made by maintainers with a signed tag; see [docs/releasing.md](docs/releasing.md).

By contributing you agree that your contributions are licensed under the terms of both the MIT and the Apache-2.0 license, like the project.
