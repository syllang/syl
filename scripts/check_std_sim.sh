#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
workspace=$PWD
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
compiler=(cargo run --quiet -p sylc --)
if [[ -n ${SYLC:-} ]]; then compiler=("$SYLC"); fi

if ! command -v verilator >/dev/null; then
    echo 'error: verilator is required for std cycle simulation' >&2
    exit 1
fi

for package in pulse skid arbiter cdc mem fifo bus uart spi i2c; do
    "${compiler[@]}" --std-root examples/std --out "$tmp/$package.sv" "examples/std/$package.syl"
done
"${compiler[@]}" --std-root examples/std --out "$tmp/soc.sv" examples/soc
"${compiler[@]}" --std-root examples/std --out "$tmp/typed.sv" tests/sim/typed_test.syl
cat "$tmp/bus.sv" tests/sim/bus_echo_test.sv >"$tmp/echo.sv"
verilator --lint-only --sv --top-module AxiLink -GDATA_W=64 "$tmp/typed.sv"
if command -v iverilog >/dev/null; then
    # Elaborate all roots, including imported cells and their sequential paths.
    iverilog -g2012 -tnull "$tmp/typed.sv"
    iverilog -g2012 -tnull "$tmp/soc.sv"
    iverilog -g2012 -tnull "$tmp/i2c.sv"
fi

# Native elaboration must reject bad parameters before the first clock edge.
reject() {
    local source=$1 top=$2 diagnostic=$3
    shift 3
    if "${compiler[@]}" sim --std-root examples/std "$source" --top "$top" \
        --cycles 0 "$@" >"$tmp/diagnostic" 2>&1 ||
        ! grep -Fq "$diagnostic" "$tmp/diagnostic"; then
        cat "$tmp/diagnostic" >&2
        echo "expected rejection of $top $*" >&2
        exit 1
    fi
    echo "PASS rejected $top $*"
}

reject_fifo() {
    reject examples/std/fifo.syl "$@" --param T_WIDTH=8
}
reject_fifo SyncFifo 'DEPTH = 0' --param DEPTH=0
reject_fifo SyncFifo 'ADDR_W too small' --param DEPTH=9 --param ADDR_W=3
reject_fifo SyncFifo 'ADDR_W too small' --param DEPTH=6 --param ADDR_W=2
reject_fifo StreamSyncFifo 'CNT_W too small' --param CNT_W=3
reject_fifo AsyncFifo 'DEPTH == 2^ADDR_W' --param DEPTH=6
reject_fifo StreamAsyncFifo 'DEPTH == 2^ADDR_W' --param ADDR_W=4

for divider in 0 65537; do
    reject examples/soc SerialLogger 'UartTx requires 1 <= CLOCKS_PER_BIT <= 65536' \
        --param CLOCKS_PER_BIT="$divider"
done

reject examples/std/spi.syl SpiController 'MODE in 0..3' --param MODE=4
for divider in 0 65537; do
    reject examples/std/spi.syl SpiController '1 <= HALF_PERIOD <= 65536' \
        --param HALF_PERIOD="$divider"
done

for divider in 1 65537; do
    reject examples/std/i2c.syl I2cController '2 <= HALF_PERIOD <= 65536' \
        --param HALF_PERIOD="$divider"
done
for limit in 63 16777217; do
    reject examples/std/i2c.syl I2cRegisterController 'HALF_PERIOD + 4 <= WAIT_LIMIT <= 16777216' \
        --param WAIT_LIMIT="$limit"
done

# Ordinary place preserves generic module boundaries. Inline the same
# guard at the call site to evaluate concrete parameters during check/emit.
check_geometry() {
    local guard=$1 params=$2 expected=${3:-} mode
    local source="$tmp/geometry_test.syl"
    printf 'use std.fifo.%s\ncell GeometryTest() { inplace %s<%s>() }\n' \
        "$guard" "$guard" "$params" >"$source"
    for mode in check emit; do
        local args=("$mode" --std-root examples/std "$source")
        if [[ $mode == emit ]]; then args+=(--out "$tmp/geometry.sv"); fi
        if [[ -z $expected ]]; then
            "${compiler[@]}" "${args[@]}"
        elif "${compiler[@]}" "${args[@]}" >"$tmp/diagnostic" 2>&1 ||
            ! grep -Fq "$expected" "$tmp/diagnostic"; then
            cat "$tmp/diagnostic" >&2
            echo "expected $mode to reject $guard<$params>" >&2
            exit 1
        fi
    done
    echo "PASS check and emit $guard<$params>"
}

check_geometry CheckSyncFifo '0, 3, 4' 'DEPTH >= 1'
check_geometry CheckSyncFifo '6, 2, 4' 'ADDR_W too small'
check_geometry CheckSyncFifo '8, 3, 3' 'CNT_W too small'
check_geometry CheckSyncFifo '1, 0, 1' 'ADDR_W too small'
check_geometry CheckSyncFifo '1, 1, 0' 'CNT_W too small'
check_geometry CheckAsyncFifo '6, 3' 'DEPTH == 2^ADDR_W'
check_geometry CheckAsyncFifo '1, 0' 'DEPTH == 2^ADDR_W'
check_geometry CheckSyncFifo '1, 1, 1'
check_geometry CheckSyncFifo '6, 3, 3'
check_geometry CheckSyncFifo '8, 3, 4'
check_geometry CheckAsyncFifo '2, 1'
check_geometry CheckSyncFifo '1'
check_geometry CheckSyncFifo '6, _, 4'
check_geometry CheckSyncFifo '9, _, _'
check_geometry CheckAsyncFifo '16'

# Icarus may return success after an initial $error. Check its output too.
fifo_widths() {
    local widths addr count
    for widths in '3 31' '3 32' '31 4' '32 4'; do
        read -r addr count <<< "$widths"
        "${compiler[@]}" sim --std-root examples/std examples/std/fifo.syl --top SyncFifo \
            --param T_WIDTH=8 --param DEPTH=6 --param ADDR_W="$addr" --param CNT_W="$count" \
            --cycles 2 --fail-on-x
        if command -v iverilog >/dev/null && command -v vvp >/dev/null; then
            iverilog -g2012 -s FifoWidthTest -o "$tmp/wide_fifo" \
                -PFifoWidthTest.ADDR_W="$addr" -PFifoWidthTest.CNT_W="$count" \
                "$tmp/fifo.sv" tests/sim/fifo_width_test.sv
            vvp "$tmp/wide_fifo" >"$tmp/wide_fifo.log" 2>&1
            if grep -Eq 'ERROR:|FATAL:' "$tmp/wide_fifo.log"; then
                cat "$tmp/wide_fifo.log" >&2
                return 1
            fi
        fi
        if command -v yosys >/dev/null; then
            yosys -Q -q -p "read_verilog -sv $tmp/fifo.sv;
                chparam -set T_WIDTH 8 -set DEPTH 6 -set ADDR_W $addr -set CNT_W $count SyncFifo;
                hierarchy -check -top SyncFifo; proc; check -assert"
        fi
        echo "PASS SyncFifo DEPTH=6 ADDR_W=$addr CNT_W=$count"
    done
}

simulate() {
    local package=$1 top=$2 bench=$3 flags=$4
    shift 4
    local obj
    obj=$(TMPDIR="$tmp" mktemp -d)
    verilator --lint-only --sv --top-module "$top" "$@" "$tmp/$package.sv"
    verilator --cc --exe --build -j 2 --sv --top-module "$top" --Mdir "$obj" "$@" \
        -CFLAGS "-std=c++17 $flags" "$tmp/$package.sv" "$workspace/tests/sim/${bench}_test.cpp" -o sim
    "$obj/sim"
    echo "PASS $top"
}

# Keep separate build directories for repeated tops and limit parallel builds.
control_tests() {
    verilator --lint-only --sv --top-module RisingEdgeDetector "$tmp/pulse.sv"
    verilator --lint-only --sv --top-module FallingEdgeDetector "$tmp/pulse.sv"
    simulate pulse EdgeDetector pulse ""
    simulate pulse PulseStretcher pulse -DTEST_STRETCHER
    simulate skid SkidBuffer skid "" -GT_WIDTH=8
    simulate arbiter PriorityArbiter arbiter -DTEST_FIXED -GN=7
    simulate arbiter RoundRobinArbiter arbiter "" -GN=5
    simulate arbiter StreamPriorityArbiter arbiter -DTEST_PRIORITY_STREAM -GN=3 -GT_WIDTH=8
}

cdc_tests() {
    simulate cdc TwoStageBitSync cdc ""
    simulate cdc Sync2FFAsyncLow cdc -DTEST_ASYNC_LOW
    simulate cdc PulseSynchronizer cdc -DTEST_PULSE_SYNC
    simulate cdc GraySync cdc -DTEST_GRAY
    simulate cdc ResetSynchronizer cdc -DTEST_RESET
    simulate typed ResetChain cdc -DTEST_RESET_CHAIN
}

memory_tests() {
    simulate mem SinglePortRam mem -DTEST_SINGLE_PORT -GT_WIDTH=8
    simulate mem SimpleDualPortRam mem "" -GT_WIDTH=8
    simulate mem DistributedRam mem -DTEST_DISTRIBUTED -GT_WIDTH=8
    simulate mem ByteMaskedRam masked ""
}

fifo_tests() {
    simulate fifo SyncFifo fifo "" -GT_WIDTH=8
    simulate fifo SyncFifo fifo -DTEST_DEPTH=1 -GT_WIDTH=8 -GDEPTH=1
    simulate fifo SyncFifo fifo -DTEST_DEPTH=6 -GT_WIDTH=8 -GDEPTH=6
    simulate fifo SyncFifo fifo -DTEST_DEPTH=9 -GT_WIDTH=8 -GDEPTH=9
    simulate fifo StreamSyncFifo fifo -DTEST_STREAM -GT_WIDTH=8
    simulate typed PacketFifo fifo "-DTEST_PACKET -DTEST_STREAM -DTEST_DEPTH=6"
}

system_tests() {
    simulate fifo AsyncFifo async_fifo "" -GT_WIDTH=32
    simulate fifo StreamAsyncFifo async_fifo -DTEST_STREAM -GT_WIDTH=32
    simulate bus SimpleBusDecoder bus ""
    simulate echo BusEchoTest bus -DTEST_ECHO
    simulate uart UartTx uart -DTEST_CLOCKS_PER_BIT=7 -GCLOCKS_PER_BIT=7
    simulate soc SerialLogger soc ""
}

peripheral_tests() {
    local mode half
    for mode in 0 1 2 3; do
        half=$((mode + 1))
        simulate spi SpiController spi "-DTEST_MODE=$mode -DTEST_HALF_PERIOD=$half" \
            -GMODE="$mode" -GHALF_PERIOD="$half"
    done
    verilator --lint-only --sv --top-module I2cPads "$tmp/i2c.sv"
    if command -v iverilog >/dev/null && command -v vvp >/dev/null; then
        iverilog -g2012 -s I2cPadsTest -o "$tmp/pads" "$tmp/i2c.sv" tests/sim/i2c_pads_test.sv
        vvp "$tmp/pads"
    fi
    simulate i2c I2cController i2c "-DTEST_HALF_PERIOD=2 -DTEST_WAIT_LIMIT=6" \
        -GHALF_PERIOD=2 -GWAIT_LIMIT=6
    simulate i2c I2cRegisterController i2c "-DTEST_REGISTER -DTEST_HALF_PERIOD=60 -DTEST_WAIT_LIMIT=128" \
        -GWAIT_LIMIT=128
}

# Run synthesis in the scratch directory so ABC history stays out of the tree.
synthesis() (
    cd "$tmp"
    for mode in 0 1 2 3; do
        yosys -Q -q -p "read_verilog -sv spi.sv; chparam -set MODE $mode SpiController;
            hierarchy -check -top SpiController; proc; select -assert-none t:\$dlatch;
            synth_ice40 -top SpiController; check -assert"
        echo "PASS synthesis SpiController MODE=$mode"
    done
    for top in I2cController I2cRegisterController; do
        yosys -Q -q -p "read_verilog -sv i2c.sv; hierarchy -check -top $top;
            proc; select -assert-none t:\$dlatch; synth_ice40 -top $top; check -assert"
        echo "PASS synthesis $top"
    done
    yosys -Q -q -p 'read_verilog -sv i2c.sv; hierarchy -check -top I2cPads;
        synth_ice40 -top I2cPads; select -assert-count 2 t:$_TBUF_; check -assert'
    echo 'PASS synthesis I2cPads'
    for top in SinglePortRam SimpleDualPortRam DistributedRam; do
        yosys -Q -q -p "read_verilog -sv mem.sv; hierarchy -check -top $top; proc; memory; check -assert"
        echo "PASS synthesis $top"
    done
    yosys -Q -q -p "read_verilog -sv cdc.sv; hierarchy -check -top Sync2FFAsyncLow; proc; check -assert"
    echo 'PASS synthesis Sync2FFAsyncLow'
    yosys -Q -q -p 'read_verilog -sv typed.sv; hierarchy -check -top ResetChain;
        proc; flatten; opt; select -assert-count 2 t:$adff; check -assert'
    echo 'PASS synthesis ResetChain'
    yosys -Q -q -p 'read_verilog -sv echo.sv; hierarchy -check -top BusEchoTest;
        proc; flatten; opt; check -assert'
    echo 'PASS synthesis BusEchoTest'
    # For every input word, prove the mapped mux selects the granted lane.
    yosys -Q -q -p 'read_verilog -sv arbiter.sv; chparam -set N 4 -set T_WIDTH 8 OneHotMux;
        hierarchy -check -top OneHotMux; proc; flatten; tribuf -logic; opt;
        synth -top OneHotMux; check -assert; select -assert-none t:$tribuf;
        sat -verify -set grant 0 -prove word 0;
        sat -verify -set grant 1 -prove word words[7:0];
        sat -verify -set grant 2 -prove word words[15:8];
        sat -verify -set grant 4 -prove word words[23:16];
        sat -verify -set grant 8 -prove word words[31:24]'
    echo 'PASS synthesis OneHotMux'
    for top in SimpleDualPortRam ByteMaskedRam AsyncFifo; do
        local package=mem width='-set T_WIDTH 32'
        if [[ $top == AsyncFifo ]]; then package=fifo; fi
        if [[ $top == ByteMaskedRam ]]; then width='-set LANES 4'; fi
        local setup="read_verilog -sv $package.sv; chparam $width -set DEPTH 512 -set ADDR_W 9 $top;
            hierarchy -check -top $top; proc; select -assert-none t:\$dlatch t:\$adlatch t:\$dlatchsr;"
        yosys -Q -q -p "$setup synth_xilinx -flatten -family xc7 -top $top;
            select -assert-none t:LDCE t:LDPE; select -assert-count 1 t:RAMB18E1; check -assert"
        echo "PASS xc7 $top 1 RAMB18E1"
        if [[ $top == ByteMaskedRam ]]; then
            yosys -Q -q -p "$setup synth_ecp5 -top $top; select -assert-count 1 t:DP16KD; check -assert"
            echo "PASS ecp5 $top 1 DP16KD"
        fi
    done
    # Lower one-hot internal buses to logic before checking for conflicting drivers.
    yosys -Q -q -p 'read_verilog -sv soc.sv; hierarchy -check -top SerialLogger;
        proc; flatten; tribuf -logic; opt; select -assert-none t:$tribuf;
        check -assert; synth -top SerialLogger; check -assert'
    echo 'PASS synthesis SerialLogger'
)

suites=(fifo_widths control_tests cdc_tests memory_tests fifo_tests system_tests peripheral_tests)
if command -v yosys >/dev/null; then
    suites+=(synthesis)
else
    echo 'SKIP std synthesis: yosys is missing'
fi
pids=()
for suite in "${suites[@]}"; do
    "$suite" >"$tmp/$suite.log" 2>&1 &
    pids+=("$!")
done
status=0
for i in "${!suites[@]}"; do
    log="$tmp/${suites[i]}.log"
    if wait "${pids[i]}"; then
        grep '^PASS ' "$log"
    else
        cat "$log" >&2
        status=1
    fi
done
exit "$status"
