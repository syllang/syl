#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sylc_bin=${SYLC:-sylc}
"$sylc_bin" --package-root . --top WishboneClient --param A=64 --param W=64 \
    interconnect/variants.syl --out "$tmp/bus.sv"
mkdir "$tmp/cores"
cp -r cores/coherence "$tmp/cores/"
for p in riscv inorder mmu privileged fp; do ln -s "$PWD/cores/$p" "$tmp/cores/$p"; done
for p in extensions packages; do ln -s "$PWD/$p" "$tmp/$p"; done
pair="$tmp/cores/coherence/pair.syl"
for mode in baseline stale reservation; do
    cp cores/coherence/pair.syl "$pair"
    case "$mode" in
        stale)
            # A missing low byte on eviction loses the message payload.
            sed -i 's/cmd_data := wb_line.bits/cmd_data := wb_line.bits and 0xffffffffffffff00/' "$pair"
            arg=+litmus
            reason="MP stale payload";;
        reservation)
            # Ignore conflicting stores on one reservation.
            sed -i 's/kill0: Bit := clear0 or .*/kill0: Bit := clear0/' "$pair"
            arg=+wide
            reason="invalid ticket";;
    esac
    (cd "$tmp" && "$sylc_bin" --package-root . --top CoherentCluster --param X=64 \
        "$tmp/cores/coherence/cluster.syl" --out "$tmp/cluster.sv")
    iverilog -g2012 -DXLEN=64 -DFP=0 -DWB -s cluster_test -o "$tmp/test" \
        "$tmp/cluster.sv" "$tmp/bus.sv" tests/coherence/cluster_test.sv \
        2>"$tmp/compile.log" || { cat "$tmp/compile.log"; exit 1; }
    if [ "$mode" = baseline ]; then
        vvp "$tmp/test" +litmus
        vvp "$tmp/test" +wide
        vvp "$tmp/test" +pmp
    else
        if vvp "$tmp/test" "$arg" >"$tmp/result" 2>&1; then
            echo "surviving mutant $mode"
            exit 1
        fi
        grep -F "$reason" "$tmp/result" || { cat "$tmp/result"; exit 1; }
        echo "PASS rejected $mode"
    fi
done
