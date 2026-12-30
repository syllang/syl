"""Build and independently reinstall the long-test assembly matrix offline."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from run_test import LAB, PROFILES, digest, selected_binding


def install(args):
    installer = args.lab / "profiles/c/install.py"
    args.binding_set = args.out / "set"
    args.compiler_sha = digest(Path(args.sylc))
    args.out.mkdir(parents=True)
    for profile in ([args.profile] if args.profile else PROFILES):
        top, _, params = PROFILES[profile]
        package = args.binding_set / profile
        command = [sys.executable, "-IB", installer, "--lab", args.lab, "--profile", top]
        for parameter in params:
            command.extend(["--param", parameter])
        for extra in (["--out", package],
                      ["--out", args.out / "verify" / profile, "--verify", package / "assembly.json"]):
            print(*command, *extra, flush=True)
            subprocess.run(command + extra, env=dict(os.environ, SYLC=args.sylc), check=True)
        selected_binding(args, profile)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--lab", type=Path, default=LAB)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--profile", choices=PROFILES)
    parser.add_argument("--sylc", default=os.environ.get("SYLC", "sylc"))
    args = parser.parse_args()
    args.sylc = str(Path(shutil.which(args.sylc) or args.sylc).resolve(strict=True))
    install(args)
