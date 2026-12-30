#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sylc_bin=${SYLC:-sylc}
run_rtl() {
    vvp "$tmp/test" "$@" | tee "$tmp/run.log"
    grep -q '^PASS RV' "$tmp/run.log"
}
echo 'xlen,F,D,bus,result' > "$tmp/matrix.csv"
for bus in AXI WB TL; do
    case $bus in
        AXI) top=BusClient; src=client;;
        WB) top=WishboneClient; src=variants;;
        TL) top=TileLinkClient; src=variants;;
    esac
    "$sylc_bin" --package-root . --top "$top" --param A=64 --param W=64 \
        "interconnect/$src.syl" --out "$tmp/$bus.sv"
done
for profile in 320 640 321 641 642; do
    x=${profile:0:2}
    fp=${profile:2:1}
    f=false; d=false
    if [ "$fp" -gt 0 ]; then f=true; fi
    if [ "$fp" -eq 2 ]; then d=true; fi
    "$sylc_bin" --package-root . --top CoherentCluster --param X=$x --param F=$f --param D=$d \
        cores/coherence/cluster.syl --out "$tmp/cluster.sv"
    for bus in AXI WB TL; do
        echo "$bus RV$x F=$f D=$d"
        iverilog -g2012 -DXLEN=$x -DFP=$fp -D"$bus" -s cluster_test -o "$tmp/test" \
            "$tmp/cluster.sv" "$tmp/$bus.sv" tests/coherence/cluster_test.sv \
            2>"$tmp/compile.log" || { cat "$tmp/compile.log"; exit 1; }
        if [ "$fp" -eq 0 ]; then
            run_rtl
            run_rtl +denied
            run_rtl +pmp
            if [ "$x" -eq 64 ]; then run_rtl +high; fi
            run_rtl +litmus
            run_rtl +wide
        elif [ "$x" -eq 64 ]; then
            run_rtl +wide
        else
            run_rtl
        fi
        echo "$x,$f,$d,$bus,pass" >> "$tmp/matrix.csv"
    done
done
reject() {
    if "$sylc_bin" sim --package-root . --top CoherentCluster --param X="$1" \
        --param F="$2" --param D=true cores/coherence/cluster.syl >"$tmp/bad" 2>&1; then
        echo "unexpected acceptance RV$1 F=$2 D=true"
        exit 1
    fi
    grep -F "$3" "$tmp/bad" || { cat "$tmp/bad"; exit 1; }
    echo "$1,$2,true,all,rejected $3" >> "$tmp/matrix.csv"
}
reject 32 false "D requires F"
reject 64 false "D requires F"
reject 32 true "64-bit data port"
cat "$tmp/matrix.csv"
if [ "$#" -gt 0 ]; then cp "$tmp/matrix.csv" "$1"; fi
