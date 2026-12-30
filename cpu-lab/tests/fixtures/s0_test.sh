#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
export SYLC
SYLC=$(realpath "${SYLC:-$(command -v sylc)}")
python3 -B tests/rv32/rv32_differential_test.py "$@"
"$SYLC" test --std-root examples/std examples/std/skid.syl \
    --plan examples/verification/skid_test.json
python3 -IB tests/formal/axi_dma_test.py
