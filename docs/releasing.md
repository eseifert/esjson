# Releasing

A release is started by pushing a signed tag `vX.Y.Z` to GitHub. Until 1.0.0, releases are tagged on `main` only: there are no release branches, and the workflow rejects a tag whose commit is not on `main`. The tag runs [`.github/workflows/wheels.yml`](../.github/workflows/wheels.yml), which checks, builds and tests everything and only then publishes it; nothing is uploaded from a developer machine (the one exception was the first crates.io upload, see below).

```mermaid
flowchart LR
    tag(["signed tag vX.Y.Z"])
    version["<b>version</b><br/>tag signed and verified by GitHub,<br/>commit on main,<br/>version strings agree,<br/>changelog section dated"]
    build["<b>build</b><br/>8 wheels (cibuildwheel),<br/>each tested and checked<br/>by check_wheel.py"]
    crossbin["<b>crossbin</b><br/>all systems present,<br/>none needs a newer one<br/>than documented"]
    sdist["<b>sdist</b><br/>a wheel built from<br/>the sdist alone, tested"]
    test["<b>test</b><br/>installed wheels on 3.10,<br/>3.15 and 3.15t, every<br/>OS and architecture:<br/>tests, fallback mode,<br/>test_json, the published<br/>compatibility checks"]
    pypi["<b>PyPI</b><br/>trusted publishing,<br/>attestations"]
    crates["<b>crates.io</b><br/>trusted publishing"]
    release["<b>GitHub release</b><br/>changelog section,<br/>wheels and sdist"]
    tag --> version & build & sdist
    build --> test & crossbin
    version & crossbin & sdist & test --> pypi & crates
    pypi & crates --> release
```

The same workflow runs without publishing on pull requests that touch packaging files, and on demand (`gh workflow run wheels.yml --ref main`), which is the way to try a release build before tagging.

## Checklist

1. Set the new version in `Cargo.toml` (`workspace.package.version`), in the `esjson-core` dependency of `crates/esjson-capi/Cargo.toml`, in `pyproject.toml` and in `python/esjson/__init__.py` (`__version__`), then run `cargo update -w` for `Cargo.lock` and `(cd fuzz && cargo +nightly update -w)` for `fuzz/Cargo.lock`. In `README.md`, set the version in the status line and regenerate the compatibility tables with the new version (`bench/compat_matrix.py` and `--summary`). `scripts/release.py check` confirms that all of them agree and that `CHANGELOG.md` is in order; CI runs it on every push.
2. In `CHANGELOG.md`, rename `[Unreleased]` to `## [X.Y.Z] - YYYY-MM-DD`, start a new empty `[Unreleased]` section and update the links at the bottom (`[Unreleased]` compares `vX.Y.Z...HEAD`). The section becomes the text of the GitHub release.
3. Commit (`Release X.Y.Z`), push to `main` and wait for CI. Optionally run the wheels workflow on `main` (`gh workflow run wheels.yml --ref main`).
4. Check and tag the release commit on `main`: `scripts/release.py check --tag vX.Y.Z`, then `git tag -s vX.Y.Z -m "esjson X.Y.Z"` and `git push origin vX.Y.Z`.
5. Afterwards, look at the PyPI page, crates.io, docs.rs and the GitHub release.

## Oldest supported systems

The job `crossbin` checks the wheels of all platforms together against [`crossbin.toml`](../crossbin.toml): the oldest Windows, macOS and glibc versions they may need, and that each system has a wheel. To check wheels locally, run `crossbin check --strict DIR` in the repository; `crossbin explain RULE` tells more about a finding. If a limit has to change, for example because a new Rust version drops an old system, change `crossbin.toml`, the table in [docs/compatibility.md](compatibility.md#supported-systems) and the installation section of the README together, and add a changelog entry.

## One-time setup

* **Signing key**: the `version` job rejects lightweight tags and tags whose signature GitHub did not verify. Sign with a GPG or SSH key that is registered as a *signing* key on your GitHub account, with a tagger email that is a verified address of that account (`git config tag.gpgSign true` signs every tag).
* **PyPI**: a trusted publisher for the project `esjson` (a pending publisher before the first release) with owner `eseifert`, repository `esjson`, workflow `wheels.yml` and environment `pypi`.
* **crates.io**: trusted publishing cannot create a crate, so a maintainer published 0.1.0 of both crates with a short-lived API token scoped to publishing new crates (`cargo publish --workspace`). Each crate's settings page then gets a trusted publisher with owner `eseifert`, repository `esjson`, workflow `wheels.yml` and environment `crates-io`, and the token is revoked. The `crates` job skips versions that are already on crates.io, so the `v0.1.0` tag needed no token.
* **GitHub environments** `pypi` and `crates-io`: limit deployments to tags matching `v*`, without required reviewers: the signed tag is the only approval a release needs.
* **Tag protection** (recommended): a repository ruleset that allows only maintainers to create, update or delete tags matching `v*`.

## When something fails

* Before anything is published (jobs `version`, `build`, `crossbin`, `sdist`, `test`): delete the tag (`git push --delete origin vX.Y.Z` and `git tag -d vX.Y.Z`), fix the problem on `main`, and tag again.
* After a partial upload: re-run the failed jobs. PyPI skips files it already has, and the `crates` job skips published crate versions.
* Published versions cannot be replaced on PyPI or crates.io. Fix a broken release with a new patch release and yank the broken one (`cargo yank`, and "Yank" on PyPI).
