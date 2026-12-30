"""Capture and check a standalone design. No paths from imported records are opened."""

from hashlib import sha256
import json
import os
from pathlib import Path
from shutil import which
import subprocess


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique(items):
    result = {}
    for name, value in items:
        require(name not in result, f"duplicate key {name}")
        result[name] = value
    return result


def read(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def digest(path):
    with path.open("rb") as stream:
        result = sha256()
        while chunk := stream.read(1024 * 1024):
            result.update(chunk)
        return result.hexdigest()


def fingerprint(value):
    return sha256(json.dumps(value, sort_keys=True, separators=(",", ":"),
                             allow_nan=False).encode()).hexdigest()


def run(args, command, *options):
    resources = [x for r in args.resource for x in ("--resource", r)]
    # A generated package includes reserved decoders used by the installer
    # even if the emitted top never imports them. Match the editor's roots.
    inputs = args.root if args.profile else args.source
    return subprocess.check_output(
        [args.sylc, command, "--package-root", args.root, inputs, *resources, *options],
        cwd=args.root,
    )


def config(args):
    args.sylc = Path(which(os.environ.get("SYLC", "sylc")) or "sylc").resolve(strict=True)
    args.source.relative_to(args.root)
    require(args.root.is_dir() and args.source.is_file(), "missing design inputs")
    pins = [args.bindings, *args.pin]
    require(len(set(pins)) == len(pins), "duplicate pin")
    assembly = None
    if args.profile:
        from assembly import verify_install
        assembly = verify_install(args)
    return dict(assembly=assembly, compiler=digest(args.sylc), resources=sorted(args.resource),
                root=str(args.root), source=str(args.source),
                bindings=str(args.bindings), inputs={str(p): digest(p) for p in pins})


def inventory(args, current):
    files = ("instance.json", "design.sv", "rtl.json")
    return dict(schema="syl.debug.build/1", **current,
                files={name: digest(args.out / name) for name in files})


def probes(args):
    data = read(args.bindings)
    if args.profile:
        from assembly import resolve
        data = resolve(args, data)
    else:
        require(set(data) == {"package", "probes"} and isinstance(data["probes"], list),
                "invalid contribution manifest")
        require(isinstance(data["package"], str) and data["package"].strip(), "missing package")
    for probe in data["probes"]:
        fields = {"slot", "stage", "install", "signal"}
        if args.profile or "reason" in probe:
            fields.add("reason")
        if args.profile:
            fields.add("binding")
        require(set(probe) in (fields, fields | {"mask", "value"}), "invalid probe")
        require(type(probe["slot"]) is int and probe["slot"] >= 0, "invalid slot")
        for key in fields - {"slot", "binding"}:
            require(isinstance(probe[key], str) and probe[key].strip(), f"invalid {key}")
        if "mask" in probe:
            mask, value = probe["mask"], probe["value"]
            require(type(mask) is int and type(value) is int and mask > 0 and
                    value >= 0 and value & mask == value, "invalid decode")
    return data


def capture(args):
    current = config(args)
    data = probes(args)
    args.out.mkdir(parents=True, exist_ok=False)
    instance_file = args.out / "instance.json"
    params = [x for binding in args.param for x in ("--param", binding)]
    run(args, "instance", "--top", args.top, *params, "--out", instance_file)
    instance = read(instance_file)
    require(all(image.get("sha256") for image in instance["resources"]),
            "missing image pin, pass --resource DECLARED=PATH")
    run(args, "emit", "--instance", instance_file, "--out", args.out / "design.sv",
        "--source-map", args.out / "rtl.json")
    for signal in sorted({p["signal"] for p in data["probes"]}):
        inspect(args, signal)
    require(current == config(args), "changed inputs during capture")
    record = inventory(args, current)
    path = args.out / "debug.json"
    path.write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
    for artifact in args.out.iterdir():
        artifact.chmod(0o444)
    return dict(debug_build=fingerprint(record), design=instance["module"])


def verify(args):
    record = inventory(args, config(args))
    require(read(args.out / "debug.json") == record, "stale build, input or artifact")
    run(args, "check", "--instance", args.out / "instance.json")
    return fingerprint(record)


def inspect(args, signal):
    report = json.loads(run(args, "inspect", "--instance", args.out / "instance.json",
                            "--signal", signal, "--focus", "--json",
                            "--max-depth", "2", "--max-paths", "8"))
    require(report["schema_version"] == 2, "unsupported inspection")
    return report


def locate(args, report):
    signal, = report["signals"]
    owner = report["hierarchy"][-1]
    source = signal["source"]
    require(source and owner["canonical_path"], "missing signal declaration")
    rtl = read(args.out / "rtl.json")
    require((rtl["kind"], rtl["schema_version"], rtl["layout"], rtl["mode"]) ==
            ("syl.sourceMap", 1, "combined", "concrete"), "unsupported RTL map")
    matches = []
    # Match compiler-supplied identities and declaration spans. A module
    # range or a same-spelled port in a sibling is never a substitute.
    for module in rtl["modules"]:
        if ".".join(module["canonical_path"]) != owner["canonical_path"]:
            continue
        for symbol in module["symbols"]:
            span = symbol["source"]
            if (span and symbol["name"] == signal["physical_name"] and
                    span["uri"] == source["uri"] and span["range"] == source["range"]):
                matches.append((module, symbol))
    require(len(matches) == 1, "missing or ambiguous RTL declaration")
    module, symbol = matches[0]
    path = args.out / "design.sv"
    generated = symbol["generated"]
    require(module["sha256"] == digest(path) and generated["uri"] == path.as_uri(),
            "stale RTL file")
    start, end = generated["start_byte"], generated["end_byte"]
    require(path.read_bytes()[start:end] == symbol["name"].encode(), "invalid RTL range")
    return dict(declaration=source, rtl=generated, drivers=signal["drivers"],
                hierarchy=report["hierarchy"], signal=signal["id"],
                implementation=owner["canonical_path"], parameters=owner["parameters"])
