"""Run the fabric, command adapters and board tests on Syl and SystemVerilog."""
import argparse
from pathlib import Path

from test_pair import pair_test
from test_clients import client_test, config_test
from test_target import target_test, board_test


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--seed", type=int, default=20261230)
    args = parser.parse_args()
    print("seed", args.seed)
    for width, bits in ((32, 8), (64, 2)):
        pair_test(args.out, width, bits, args.seed + int(width == 64))
        for top in ("BusClient", "WishboneClient", "TileLinkClient"):
            client_test(args.out, top, width)
    target_test(args.out)
    board_test(args.out)
    config_test()


if __name__ == "__main__":
    main()
