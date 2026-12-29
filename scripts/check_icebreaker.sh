#!/usr/bin/env bash
# Run the board simulation. --bitstream NEW_DIR also requires Yosys,
# nextpnr-ice40 and icepack. It builds and checks an image without flashing.
set -euo pipefail
if [[ ${1:-} == --help ]]; then
    echo "Usage: $0 [--bitstream NEW_DIR]"
    echo "Simulate IcebreakerLogger and optionally route and pack it. Never flashes a board."
    exit 0
fi
out=
if [[ $# == 2 && $1 == --bitstream && -n $2 ]]; then
    out=$2
    if [[ $out != /* ]]; then out=$PWD/$out; fi
    if [[ -e $out || -L $out ]]; then
        echo "error: output already exists: $out" >&2
        exit 1
    fi
elif [[ $# != 0 ]]; then
    echo "Usage: $0 [--bitstream NEW_DIR]" >&2
    exit 2
fi

cd "$(dirname "$0")/.."
root=$PWD
board=examples/boards/icebreaker
compiler=(cargo run --offline --locked --quiet -p sylc --)
if [[ -n ${SYLC:-} ]]; then compiler=("$SYLC"); fi
if [[ -n $out ]]; then
    for tool in yosys nextpnr-ice40 icepack; do
        command -v "$tool" >/dev/null || { echo "error: --bitstream needs $tool" >&2; exit 1; }
    done
fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"${compiler[@]}" emit --std-root examples/std --out "$tmp/board.sv" "$board"
"${compiler[@]}" sim --std-root examples/std "$board" --top IcebreakerLogger \
    --cycles 4 --fail-on-x
"${compiler[@]}" sim --std-root examples/std "$board" --top LoggerReadback \
    --stimulus tests/sim/logger_readback_test.json --fail-on-x
echo 'PASS IcebreakerLogger native startup and readback'

verilator --cc --exe --build -j 2 --sv --top-module IcebreakerLogger --Mdir "$tmp/obj" \
    -CFLAGS "-std=c++17" "$tmp/board.sv" "$root/tests/sim/icebreaker_test.cpp" -o sim
"$tmp/obj/sim" "$tmp/serial.bin"
python3 -B "$board/check_serial.py" --capture "$tmp/serial.bin" --start 0 --records 2048
python3 -B tests/sim/serial_test.py

if ! command -v yosys >/dev/null; then
    echo 'SKIP iCE40 synthesis: yosys is missing'
    exit 0
fi

cp "$board/board.toml" "$board/icebreaker.pcf" "$tmp/"
cd "$tmp"
# StreamRoundRobinArbiter has a one-hot internal bus. Reduce it to a mux
# before checking for unresolved drivers and synthesizing the board.
yosys -Q -q -l synth.log -p '
    read_verilog -sv board.sv; hierarchy -check -top IcebreakerLogger
    proc; flatten; tribuf -logic; opt; select -assert-none t:$tribuf t:$dlatch
    check -assert; synth_ice40 -device u -dsp -top IcebreakerLogger -json netlist.json
    check -assert; write_verilog -noattr mapped.v'
echo 'PASS IcebreakerLogger iCE40 synthesis'

if command -v iverilog >/dev/null && command -v vvp >/dev/null && command -v yosys-config >/dev/null; then
    iverilog -g2012 -DNO_ICE40_DEFAULT_ASSIGNMENTS -s IcebreakerPowerTest -o power \
        "$(yosys-config --datdir)/ice40/cells_sim.v" mapped.v "$root/tests/sim/icebreaker_power_test.sv"
    vvp power
else
    echo 'SKIP iCE40 mapped simulation: need iverilog, vvp and yosys-config'
fi

if [[ -n $out ]]; then
    nextpnr-ice40 --up5k --package sg48 --freq 12 --seed 1 --pcf icebreaker.pcf \
        --json netlist.json --asc routed.asc --report route.json --log route.log
    python3 -B "$root/tests/sim/icebreaker_route_test.py"
    icepack routed.asc logger.bin
    test -s logger.bin
    icepack -u logger.bin check.asc
    icepack check.asc check.bin
    cmp logger.bin check.bin
    mkdir -p -- "$(dirname "$out")"
    mkdir -- "$out"
    cp board.sv board.toml netlist.json synth.log icebreaker.pcf route.json route.log routed.asc logger.bin "$out/"
    cp serial.bin "$out/rtl-uart.bin"
    echo "PASS IcebreakerLogger route and bitstream round trip: $out/logger.bin"
fi
