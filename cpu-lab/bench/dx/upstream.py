#!/usr/bin/env python3
"""Prepare an editable Scala input tree and rebuild it in a separate directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
VEXII = "ecbe1e1df2bf1a73fbdf2672d9efa640b84dca88"
LIMI = "edf477ab351a471cc0e5e1f3272b2551a2f4f9df"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def sources(root):
    return {str(f.relative_to(root)): digest(f) for f in sorted(root.rglob("*.scala"))}


def prepare(args):
    work = args.work.resolve()
    work.mkdir(parents=True)
    src = work / "src"
    src.mkdir()
    if args.limi:
        if not args.cache:
            raise ValueError("pass --cache for limi JARs")
        sys.path.insert(0, str(args.lab.resolve() / "reference/limi"))
        import regenerate
        regenerate.verify(args.limi)
        jars = regenerate.classpath(args.cache.resolve())
        for item in sorted((args.limi / "hw").rglob("*.scala")):
            target = src / item.relative_to(args.limi)
            target.parent.mkdir(exist_ok=True, parents=True)
            target.write_text(regenerate.adapt(item))
        revision = LIMI
    else:
        jars = [Path(entry).resolve() for entry in args.vexii.read_text().strip().split(os.pathsep)]
        if not jars[0].name.startswith("vexiiriscv_2.12-"):
            raise ValueError("expected sbt exported Runtime/fullClasspathAsJars")
        project = jars[0].parents[2]
        for path, rev in [(".", VEXII), ("ext/SpinalHDL", "d6adb711fdbb1bdb6c8a3db3ee3c836ac42cc40a"),
                          ("ext/rvls", "2b978b8393fc363a3efabbf686f28b14a8abcbc3")]:
            git = ["git", "-C", str(project / path)]
            if subprocess.check_output([*git, "rev-parse", "HEAD"], text=True).strip() != rev:
                raise ValueError(f"unexpected revision for {path}")
            subprocess.run([*git, "diff", "--exit-code", "HEAD", "--", ".", ":(exclude)project/plugins.sbt"],
                           check=True)
        shutil.copyfile(HERE / "Profiles.scala", src / "Profiles.scala")
        revision = VEXII
    lock = {"revision": revision, "sources": sources(src), "jars": [[str(j), digest(j)] for j in jars]}
    (work / "lock.json").write_text(json.dumps(lock, indent=2) + "\n")


def build(args):
    src = args.src.resolve()
    work = args.out.resolve()
    work.mkdir(parents=True)
    if (work.parent / "parallax-soc").exists():
        raise ValueError("limi may write to ../parallax-soc, use isolated output")
    lock = json.loads(args.lock.read_text())
    parallax = args.profile == "P2"
    if lock["revision"] != (LIMI if parallax else VEXII):
        raise ValueError("wrong upstream tree")
    jars = []
    for path, expected in lock["jars"]:
        if digest(Path(path)) != expected:
            raise ValueError(f"changed JAR {path}")
        jars.append(path)
    plugin, = [p for p in jars if "idsl-plugin" in Path(p).name]
    files = sources(src)
    (work / "sources.json").write_text(json.dumps(files, indent=2) + "\n")
    (work / "classes").mkdir()
    java = ["java", "-XX:ActiveProcessorCount=2", "-Xmx2G", "-Xss16m",
            "-cp", os.pathsep.join(["classes", *jars])]
    compile_args = ["scala.tools.nsc.Main", "-usejavacp", f"-Xplugin:{plugin}", "-d", "classes"]
    generate = ["parallax.CoreNSCSCCGen"] if parallax else ["vexiiriscv.dx.Profiles", args.profile, "soc"]
    for name, command in [("compile", [*compile_args, *(src / f for f in files)]), ("generate", generate)]:
        log = work / (name + ".log")
        with log.open("w") as stream:
            proc = subprocess.run([*java, *command], cwd=work, stdout=stream, stderr=subprocess.STDOUT)
        if proc.returncode:
            print(log.read_text()[-5000:], file=sys.stderr)
            raise RuntimeError(f"{name} failed, see {log}")
    rtl = work / "soc" / ("CoreNSCSCC.v" if parallax else "VexiiRiscv.v")
    print(digest(rtl), rtl)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True)
    setup = commands.add_parser("prepare")
    setup.set_defaults(func=prepare)
    group = setup.add_mutually_exclusive_group(required=True)
    group.add_argument("--vexii", type=Path, metavar="CLASSPATH_FILE")
    group.add_argument("--limi", type=Path)
    setup.add_argument("--work", type=Path, required=True)
    setup.add_argument("--cache", type=Path)
    setup.add_argument("--lab", type=Path, default=HERE.parents[1])
    rebuild = commands.add_parser("build")
    rebuild.set_defaults(func=build)
    rebuild.add_argument("--profile", choices=("P2", "V1", "V2", "PRIV"), required=True)
    for option in ("lock", "src", "out"):
        rebuild.add_argument("--" + option, type=Path, required=True)
    args = parser.parse_args()
    args.func(args)
