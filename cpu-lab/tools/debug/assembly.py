"""Read a checked syl-assembly installation, including rejected providers."""

import os
from pathlib import Path
from shutil import which
import subprocess

from build import digest, read, require


def verify_install(args):
    tool = Path(which(os.environ.get("SYL_ASSEMBLY", "syl-assembly"))
                or "syl-assembly").resolve(strict=True)
    out = args.root.parent
    require(args.source == out / "src/top.syl", "expected generated entry")
    subprocess.run([tool, "verify", args.profile, out], check=True,
                   stdout=subprocess.DEVNULL, env=dict(os.environ, SYLC=str(args.sylc)))
    return dict(tool=digest(tool), profile=str(args.profile),
                build=digest(out / "build.json"))


def resolve(args, data):
    require(set(data) == {"probes"} and isinstance(data["probes"], list),
            "invalid assembly probes")
    out = args.root.parent
    plan = read(out / "plan.json")
    origins = read(out / "origins.json")["definitions"]
    result = []
    for probe in data["probes"]:
        require(set(probe) == {"slot", "stage", "signal", "endpoint"}, "invalid endpoint")
        slot = plan["slots"][probe["endpoint"]]
        package = slot["implementation"].split(".")[0]
        keys = [slot["op"], slot["implementation"], slot["install"]]
        keys.extend(s["provider"] for s in plan["services"].values())
        result.append(dict(
            slot=probe["slot"], stage=probe["stage"], signal=probe["signal"],
            install=slot["install"], reason=slot["schedule"],
            mask=slot["decode"]["mask"], value=slot["decode"]["value"],
            binding=dict(package=f"{package}@{plan['packages'][package]}",
                         profile=str(args.profile), request=slot, services=plan["services"],
                         origins={name: origins[name] for name in keys}),
        ))
    return dict(probes=result)


def native(probe, report):
    """Resolve a named placement from the compiler's frozen parent edges."""
    path = report["hierarchy"]
    require(len(path) >= 2, "native probe has no parent")
    parent, child = path[-2:]
    install = probe["install"]
    require(parent["id"] + "." + install == child["id"], "wrong native placement")
    edges = [edge for edge in parent.get("assembly", [])
             if edge["dst"].startswith(install + ".")]
    require(edges and all(edge["request"] and edge["offer"] for edge in edges),
            "missing native offer or request")
    return dict(placement=child["source"], services=edges)
