#!/usr/bin/env bash
set -eu -o pipefail
src=$(cd "$(dirname "$0")" && pwd)
lab=$(cd "$src/../.." && pwd)
lab=${CPU_LAB:-$lab}
mkdir "$1"
cd "$1"
"${SYLC:-sylc}" build --package-root "$lab" --top cores.privileged.system.SystemCore \
    --param CACHE="${CACHE:-true}" --param EXT=false --param F=false --param D=false --out-dir rtl "$lab/cores/privileged/system.syl"
cd rtl
verilator -O3 -CFLAGS "-O3 -march=native" -j 2 --cc --exe --build --top-module SystemCore \
    -f filelist.f "$src/test_system.cpp"
