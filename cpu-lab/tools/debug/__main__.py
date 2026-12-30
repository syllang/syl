"""Trace one verified first architectural difference into a concrete design."""

import argparse
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parents[1]))
import events
from build import capture, digest, fingerprint, inspect, locate, probes, read, require, verify
import editor
import assembly


def seal(directory):
    return fingerprint({name: digest(directory / name)
                        for name in ("failure.json", "reference.jsonl", "actual.jsonl")})


def trace(args, build):
    result = events.replay(args.failure)
    require(result["ok"], "first difference did not replay")
    failure = result["observed"]
    require(failure["code"] == "DIFF", "missing architectural difference")
    target = failure["observed"]
    timeline = []
    with (args.failure / "actual.jsonl").open() as stream:
        header = json.loads(next(stream))
        require(header["config"].get("debug_build") == build, "wrong debug build")
        require(header["design"] == read(args.out / "instance.json")["module"], "wrong design")
        for line in stream:
            frame = json.loads(line)
            timeline.extend(dict(item, cycle=frame["cycle"]) for item in frame["debug"]
                            if item["token"] == target["token"])
            for retirement in frame["arch"]:
                if (retirement["hart"], retirement["order"]) == (target["hart"], target["order"]):
                    require(retirement == target, "wrong retirement")
                    return dict(failure=failure, retirement_cycle=frame["cycle"], timeline=timeline)
    raise ValueError("missing retirement")


def explain(args):
    require(args.evidence == seal(args.failure), "changed failure evidence")
    build = verify(args)
    result = trace(args, build)
    data = probes(args)
    insn = result["failure"]["observed"]["insn"]
    hits = []
    for event in result["timeline"]:
        matches = [p for p in data["probes"]
                   if (event["slot"], event["stage"]) == (p["slot"], p["stage"])
                   and insn & p.get("mask", 0) == p.get("value", 0)]
        require(len(matches) <= 1, "ambiguous installation")
        if not matches:
            continue
        probe, = matches
        report = inspect(args, probe["signal"])
        if args.lsp:
            editor.compare(args, probe["signal"], report)
        link = locate(args, report)
        binding = probe.get("binding")
        if binding:
            circuit = binding["request"]["unit"]["circuit"]
            require(("." + link["implementation"]).endswith("." + circuit),
                    "selected circuit differs from assembly endpoint")
        package = (binding or data)["package"]
        reason = probe.get("reason")
        if not reason:
            binding = assembly.native(probe, report)
            reason = "selected by native offer priority and capacity"
        key = dict(package=package, declaration=link["implementation"],
                   install=probe["install"], parameters=link["parameters"])
        hits.append(dict(event=event, key=key, binding=binding, reason=reason, **link))
    require(verify(args) == build and seal(args.failure) == args.evidence, "inputs changed")
    result.update(hits=hits, debug_build=build)
    if not hits:
        result["missing"] = "binding" if result["timeline"] else "dynamic probe"
    return result


def absolute(value):
    return Path(value).resolve()


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(required=True)
    save = commands.add_parser("seal")
    save.add_argument("--failure", type=absolute, required=True)
    save.set_defaults(run=lambda args: dict(evidence=seal(args.failure)))
    make = commands.add_parser("capture")
    make.add_argument("--top", required=True)
    make.add_argument("--param", action="append", default=[])
    make.set_defaults(run=capture)
    show = commands.add_parser("explain")
    show.add_argument("--failure", type=absolute, required=True)
    show.add_argument("--evidence", required=True)
    show.add_argument("--lsp")
    show.set_defaults(run=explain)
    for sub in (make, show):
        for name in ("root", "source", "bindings", "out"):
            sub.add_argument("--" + name, type=absolute, required=True)
        sub.add_argument("--profile", type=absolute)
        sub.add_argument("--resource", action="append", default=[],
                         help="DECLARED=PATH relative to --root, repeat per image")
        sub.add_argument("--pin", type=absolute, action="append", default=[])
    args = cli.parse_args()
    try:
        print(json.dumps(args.run(args), indent=2, allow_nan=False))
    except (OSError, KeyError, TypeError, ValueError, subprocess.CalledProcessError) as error:
        cli.error(str(error))


if __name__ == "__main__":
    main()
