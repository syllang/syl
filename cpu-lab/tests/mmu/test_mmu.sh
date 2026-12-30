#!/usr/bin/env bash
set -euo pipefail
lab="$(cd "$(dirname "$0")/../.." && pwd)"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"${SYLC:-sylc}" build --package-root "$lab" "$lab/cores/mmu/mmu.syl" --top Mmu --out-dir "$out"
verilator --cc --exe --build -j 2 --assert --top-module Mmu --Mdir "$out/obj" \
    "$out/Mmu.sv" "$lab/tests/mmu/test_mmu.cpp"
"$out/obj/VMmu"
