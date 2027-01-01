#!/usr/bin/env bash
# Use a fresh directory for the upstream build. Never run its Git recording hook.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(realpath "${1:?Path to LA32R-NEMU Git clone}")
run=$(realpath "${2:?Path to outputs of run_test.py}")
out=$(realpath -m "${3:?New build directory}")
rev=993f212e0fda029c9b587fac47b5626cfe5cd9e4
test "$(git -C "$repo" rev-parse "$rev^{tree}")" = 31ed3f32d33439a8e82a04be995d5c2cde6b72e6
mkdir "$out"
git -C "$repo" archive "$rev" NEMU | tar xf - -C "$out"
cd "$out/NEMU"
export NEMU_HOME=$PWD
make __NOT_DEFINED=1 git_commit= la32-reduced-ref_defconfig
make -j2 __NOT_DEFINED=1 git_commit=
lib=build/la32r-nemu-interpreter-so
gcc -O2 -fPIC -D__ISA__=la32r -D__ISA_la32r__=1 -Isrc/isa/la32r/include \
    -Iinclude -Ilib-include "$here/nemu_test.c" "$lib" -o nemu_test
sha256sum "$lib" nemu_test "$run/program.bin"
for profile in rtl scala; do
    ./nemu_test "$run/program.bin" "$run/$profile/trace.txt"
done
# Ensure the external simulator detects both bad retirement data and bad SRAM data.
awk '$1=="COMMIT" && $4!=0 && !mutated { $5="bad0bad0"; mutated=1 } 1' \
    "$run/rtl/trace.txt" > bad-reg.trace
awk '$1=="STORE" && !mutated { $5="bad0bad0"; mutated=1 } 1' \
    "$run/rtl/trace.txt" > bad-store.trace
for trace in bad-reg.trace bad-store.trace; do
    rc=0
    ./nemu_test "$run/program.bin" "$trace" || rc=$?
    test "$rc" = 1
    echo "$trace rejected"
done
