#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
compiler=(cargo run --quiet -p sylc --)
if [[ -n ${SYLC:-} ]]; then compiler=("$SYLC"); fi
mkdir -p target
work=$(TMPDIR="$PWD/target" mktemp -d)
trap 'rm -rf "$work"' EXIT

"${compiler[@]}" --out "$work/core.sv" examples/rv32/core_muldiv.syl
verilator --cc --exe --build -j 2 --sv --top-module Rv32MulDiv --Mdir "$work/obj" \
    -CFLAGS "-std=c++17" "$work/core.sv" "$PWD/tests/rv32/muldiv_test.cpp" -o sim
"$work/obj/sim"
