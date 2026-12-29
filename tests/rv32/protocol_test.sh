#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
compiler=(cargo run --quiet -p sylc --)
if [[ -n ${SYLC:-} ]]; then compiler=("$SYLC"); fi
target=(tests/rv32/protocol_test.syl --top Rv32ProtocolTest --timeout 90)

# Prove every safety assertion, then ask for concrete witnesses so bus
# traffic, fault reporting and retirement cannot all be vacuous.
"${compiler[@]}" prove "${target[@]}" --depth 8
for goal in fetch_after_stall load_retired store_fault_halt; do
    "${compiler[@]}" cover "${target[@]}" --depth 12 --goal "$goal"
done
