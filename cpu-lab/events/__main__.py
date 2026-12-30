"""Compare two event streams or reproduce a saved first difference."""

import argparse
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from events import compare, replay


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    diff = commands.add_parser("compare")
    diff.add_argument("reference_path")
    diff.add_argument("actual_path")
    diff.add_argument("--prefix", required=True)
    diff.add_argument("--first", type=int, default=1000)
    diff.add_argument("--idle", type=int, default=1000)
    diff.add_argument("--external", type=int, default=10000)
    diff.add_argument("--require-bus", action="store_true")
    commands.add_parser("replay").add_argument("directory")
    args = vars(parser.parse_args())
    operation = compare if args.pop("action") == "compare" else replay
    try:
        result = operation(**args)
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))
    print(json.dumps(result, sort_keys=True))
    return int(not result["ok"])


if __name__ == "__main__":
    sys.exit(main())
