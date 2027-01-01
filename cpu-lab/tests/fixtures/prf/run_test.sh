#!/usr/bin/env bash
set -euo pipefail
tests=$(cd "$(dirname "$0")" && pwd)
sylc=$(realpath "${SYLC:-$(command -v sylc || true)}")
original=$(realpath "${1:?Provide the path to limi/soc/CoreNSCSCC.v (edf477a)}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

python3 "$tests/drive_test.py"
python3 "$tests/small_drive_test.py"
"$sylc" sim "$tests/small_test.syl" --top SmallPrf --stimulus small_vectors_test.json --fail-on-x
python3 "$tests/extract_test.py" "$original" > reference_test.sv
if "$sylc" check "$tests/mem_test.syl" --top TwoWrites > mem_test.log 2>&1; then
    echo 'Unexpected acceptance of a double write port' >&2
    exit 1
fi
grep 'E_MIDDLE_DUPLICATE_MEM_WRITE_PORT' mem_test.log
"$sylc" sim "$tests/prf_test.syl" --top Prf --stimulus steps_test.json --fail-on-x > native_test.log
head -1 native_test.log
for stimulus in collision_*_test.json; do
    if "$sylc" sim "$tests/prf_test.syl" --top Prf --stimulus "$stimulus" > collision_test.log 2>&1; then
        echo "Collision assertion did not fire for $stimulus" >&2
        exit 1
    fi
    printf '%s: ' "$stimulus"
    grep -m1 'E_SIM.*PRF write collision' collision_test.log
done
"$sylc" emit "$tests/prf_test.syl" --top Prf --out prf_test.sv
iverilog -g2012 -s RtlTest -o prf_test.vvp prf_test.sv reference_test.sv "$tests/rtl_test.sv"
vvp prf_test.vvp > result_test.log
cat result_test.log
grep -q 'PASS 256 cycles' result_test.log
if grep -q 'ERROR:' result_test.log; then exit 1; fi
iverilog -g2012 -s CoreNSCSCC -tnull "$original" "$tests/mul_test.sv"
echo 'CoreNSCSCC elaborates with multiplier model.'
if [[ ${SYNTH:-0} = 1 ]]; then
    for top in Prf RefPrf; do
        src=prf_test.sv
        if [[ $top == RefPrf ]]; then src=reference_test.sv; fi
        yosys -Q -p "read_verilog -sv -DSYNTHESIS $src; synth_xilinx -family xc7 -top $top -noiopad -noclkbuf; stat" > "$top.log"
        echo "$top"
        grep -m1 'Estimated number of LCs' "$top.log"
    done
fi
