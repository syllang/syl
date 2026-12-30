#!/usr/bin/env bash
set -euo pipefail
lab="$(cd "$(dirname "$0")/../.." && pwd)"
bus="${BUS_ROOT:-$lab}"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"${SYLC:-sylc}" build --package-root "$lab" "$lab/cores/mmu/mmu.syl" --top Mmu --out-dir "$out/mmu"
"${SYLC:-sylc}" build --package-root "$lab" "$lab/cores/mmu/bus.syl" --top MmuBus --out-dir "$out/bridge"
"${SYLC:-sylc}" build --package-root "$bus" "$bus/interconnect/client.syl" --top BusClient \
    --param A=64 --param W=64 --param I=8 --out-dir "$out/client"
iverilog -g2012 -s test_bus -o "$out/sim" "$lab/tests/mmu/test_bus.sv" "$out"/*/*.sv
vvp "$out/sim"
