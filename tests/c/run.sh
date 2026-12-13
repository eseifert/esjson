#!/usr/bin/env bash
# Builds libesjson (debug, with Rust overflow checks) and runs the C API
# tests compiled with AddressSanitizer and UndefinedBehaviorSanitizer.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cc="${CC:-cc}"
cd "$root"
cargo build -p esjson-capi --locked
out="$root/target/c-tests"
mkdir -p "$out"
"$cc" -std=c11 -Wall -Wextra -Werror -Wpedantic -g -O1 \
  -fsanitize=address,undefined -fno-sanitize-recover=all \
  -I crates/esjson-capi/include tests/c/test_capi.c \
  -L target/debug -Wl,-rpath,"$root/target/debug" -lesjson -lm -o "$out/test_capi"
# Also check that the header is valid C++.
echo '#include "esjson.h"' | "${CXX:-c++}" -x c++ -std=c++11 -Wall -Wextra -Werror -fsyntax-only -I crates/esjson-capi/include -
ASAN_OPTIONS=detect_leaks=1 "$out/test_capi"
# Out of memory: allocations above 64 MiB fail (return NULL) instead of
# aborting; the library must report ESJSON_E_OUT_OF_MEMORY and leak nothing.
"$cc" -std=c11 -Wall -Wextra -Werror -Wpedantic -g -O1 \
  -fsanitize=address,undefined -fno-sanitize-recover=all \
  -I crates/esjson-capi/include tests/c/test_oom.c \
  -L target/debug -Wl,-rpath,"$root/target/debug" -lesjson -lm -o "$out/test_oom"
ASAN_OPTIONS=detect_leaks=1:allocator_may_return_null=1:max_allocation_size_mb=64 "$out/test_oom"
