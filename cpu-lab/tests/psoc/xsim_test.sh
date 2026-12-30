#!/usr/bin/env bash
# Invoke in the IP generation directory with Vivado's settings64.sh sourced.
set -euo pipefail
testdir=$(cd "$(dirname "$0")" && pwd)
lab=$(cd "$testdir/../.." && pwd)
sylc emit --package-root "$lab/soc/parallax/board" --top KillableMulLo --param WIDTH=32 \
    --param LATENCY=6 "$lab/soc/parallax/board/packages/mul/killable_mul_lo.syl" --out boardmul.sv
xvlog -sv boardmul.sv "$testdir/ip_test.sv"
xvlog "$XILINX_VIVADO/data/verilog/src/glbl.v" ip/parallax_ip.srcs/sources_1/ip/*/*_sim_netlist.v
xelab -mt 2 -timescale 1ns/1ps ip_test glbl -L unisims_ver -L unimacro_ver -s check_ip
xsim check_ip -runall | tee ip_test.log
grep -q 'PASS clock and multiplier' ip_test.log
