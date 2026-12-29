#!/usr/bin/env bash
# Build each design twice. This example uses no hardware and never flashes a device.
set -euo pipefail
if [[ ${1:-} == --help ]]; then
    cat <<'HELP'
Usage: bash examples/boards/review.sh NEW_DIR

Run from a checkout with the board and RV32 simulation and routing tools on PATH.
Set SYLC to a compiler executable or let Cargo build it. Keep the manifest hashes
with the review. Both targets remain unverified on physical hardware.

For an actual iCEBreaker review, run scripts/board_evidence.py capture --help.
Capture power-on and button-release separately. Use --operator only for events
you observed with the specified image. Import both into a fresh report and
check it with scripts/board_evidence.py verify REPORT --require-board.
HELP
    exit 0
fi
if [[ $# != 1 || -z ${1:-} ]]; then
    echo "Usage: $0 NEW_DIR" >&2
    exit 2
fi

out=$1
if [[ $out != /* ]]; then out=$PWD/$out; fi
mkdir -p -- "$(dirname "$out")"
mkdir -- "$out"
cd "$(dirname "$0")/../.."
review=(python3 -B scripts/board_evidence.py)
for target in icebreaker ecp5; do
    "${review[@]}" build "$target" "$out/$target"
    "${review[@]}" verify "$out/$target" --check-sources
done

# Exercise offline import with the saved RTL bytes. The timestamps label
# synthetic inputs. Neither event counts as an operator observation.
run=$out/icebreaker/run-1
for trigger in power-on button-release; do
    second=00
    if [[ $trigger == button-release ]]; then second=10; fi
    "${review[@]}" capture "$out/$trigger" --trigger "$trigger" \
        --board-id simulated --image "$run/logger.bin" --raw "$run/rtl-uart.bin" \
        --observed-at "2000-01-01T00:00:${second}Z"
done
"${review[@]}" import "$out/icebreaker" "$out/replay" "$out/power-on" "$out/button-release"
"${review[@]}" verify "$out/replay" --check-sources
