"""Export candidate identities and configuration digests for an installed comparison SDK."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def freeze(sdk):
    sdk = sdk.resolve()
    subprocess.run([sys.executable, "-IB", sdk / "install.py", "verify", sdk], check=True)
    lock = (sdk / "lock.json").read_bytes()
    files = json.loads(lock)["files"]
    sys.path.insert(0, str(sdk / "cpu-lab/tools/matrix"))
    from assemble import HOSTS, variants

    tools = {k: v for k, v in files.items() if k.startswith("bin/")}
    common = ("cores/", "packages/", "extensions/", "dma/")
    paths = {"A": "manual/", "B": "profiles/b/", "C": "profiles/c/"}
    cases = {}
    for key, route in paths.items():
        sources = {p: h for p, h in files.items()
                   if p.removeprefix("cpu-lab/").startswith(common + (route,))}
        compiler = tools["bin/sylc-c" if key == "C" else "bin/sylc"]
        identity = dict(compiler=compiler, source_tree=digest(sources))
        if key == "B":
            identity["assembly"] = tools["bin/syl-assembly"]
        for host in HOSTS:
            configs = variants(host)
            case = dict(candidate=key, host=host, **identity)
            case["configs"] = {
                config: {"parameters": params, "sha256": digest(dict(case, params=params))}
                for config, params in configs.items()
            }
            cases[f"{key}-{host}"] = case
    return dict(schema=1, sdk_lock=hashlib.sha256(lock).hexdigest(), tools=tools,
                cases=cases, cases_sha256=digest(cases))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("sdk", type=Path)
    print(json.dumps(freeze(cli.parse_args().sdk), sort_keys=True, indent=2))
