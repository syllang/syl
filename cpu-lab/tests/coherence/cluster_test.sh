#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sylc_bin=${SYLC:-sylc}
for bus in AXI WB TL; do
    case $bus in
        AXI) top=BusClient; src=client;;
        WB) top=WishboneClient; src=variants;;
        TL) top=TileLinkClient; src=variants;;
    esac
    "$sylc_bin" --package-root . --top "$top" --param A=64 --param W=64 \
        "interconnect/$src.syl" --out "$tmp/$bus.sv"
done
for x in 32 64; do
    "$sylc_bin" --package-root . --top CoherentCluster --param X=$x \
        cores/coherence/cluster.syl --out "$tmp/cluster.sv"
    for bus in AXI WB TL; do
        echo "$bus RV$x"
        iverilog -g2012 -DXLEN=$x -D"$bus" -s cluster_test -o "$tmp/test" \
            "$tmp/cluster.sv" "$tmp/$bus.sv" tests/coherence/cluster_test.sv \
            2>"$tmp/compile.log" || { cat "$tmp/compile.log"; exit 1; }
        vvp "$tmp/test"
        vvp "$tmp/test" +denied
        vvp "$tmp/test" +wide
    done
done
