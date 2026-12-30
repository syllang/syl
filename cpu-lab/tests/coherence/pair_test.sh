#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"${SYLC:-sylc}" --package-root . --top CoherentPair cores/coherence/pair.syl --out "$tmp/pair.sv"
verilator --cc --exe --build -j 2 --assert -Wno-WIDTHEXPAND -Wno-WIDTHTRUNC \
  --Mdir "$tmp/obj" --top-module CoherentPair "$tmp/pair.sv" "$PWD/tests/coherence/pair_test.cpp"
"$tmp/obj/VCoherentPair" "${1:-0x5c0de}"
