#!/usr/bin/env bash
# Hardware-counter view of one benchmark case (instructions are far more
# stable than wall time for comparing two builds).
#
#   bench/perf_stat.sh LIB OP DATASET [REPEATS]
#   bench/perf_stat.sh esjson dumps_str citm_catalog.json
#
# Runs the case in bench/run.py's worker (correctness check + timing loop)
# under `perf stat`. Requires perf and kernel.perf_event_paranoid <= 2.
# Profile with:  perf record -g -- python bench/run.py --worker LIB OP DATASET
# (build with CARGO_PROFILE_RELEASE_DEBUG=line-tables-only for line info).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
lib=${1:?lib}; op=${2:?op}; ds=${3:?dataset}; rep=${4:-5}
py="${PYTHON:-python3}"
exec perf stat -r "$rep" -e task-clock,cycles,instructions,branches,branch-misses,cache-references,cache-misses \
  "$py" "$here/run.py" --worker "$lib" "$op" "$ds" --samples 3 --min-time 0.2
