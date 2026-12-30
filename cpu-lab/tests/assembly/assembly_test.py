"""Package, installation, editor, replay and four-state integration checks."""
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import tempfile

LAB = Path(__file__).resolve().parents[2]
SOURCE = Path(os.environ.get("CPU_LAB", LAB)).resolve()
ASSEMBLY = os.environ.get("ASSEMBLY", "syl-assembly")
SYLC = os.environ.get("SYLC", "sylc")


def run(*args, failure=None, **kwargs):
    result = subprocess.run(args, text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, **kwargs)
    if failure is None:
        assert result.returncode == 0, (args, result.stdout)
    else:
        assert result.returncode and failure in result.stdout, (args, result.stdout)
    return result.stdout


def read(path):
    return json.loads(path.read_text())


def install(root):
    profiles = root / "profiles/b"
    shutil.copytree(LAB / "profiles/b", profiles)
    for lock in profiles.glob("*.lock"):
        for source, digest in read(lock)["sources"].items():
            dst = root / source
            if dst.exists():
                continue
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(SOURCE / source, dst)
            dst.chmod(0o444)
    os.environ["CPU_LAB"] = str(root)
    return profiles


def permutations(root, profiles):
    rng = random.Random(20261230)
    for host, binding in [("dma", "d"), ("p0", "p0"), ("v0", "v0")]:
        profile = profiles / (host + ".profile")
        out = root / "build" / host
        run(ASSEMBLY, "build", profile, out)
        run(ASSEMBLY, "verify", profile, out)
        files = ["plan.json", "src/top.syl", "src/bindings/" + binding + ".syl"]
        baseline = [(out / f).read_bytes() for f in files]
        manifests = {p: p.read_text() for p in [profile, *profiles.glob("*.pkg")]}
        for index in range(20):
            for path, src in manifests.items():
                lines = src.splitlines()
                rng.shuffle(lines)
                path.write_text("\n".join(lines) + "\n")
            # Separate directories force resolution instead of a cache hit.
            dest = root / f"{host}-{index}"
            run(ASSEMBLY, "generate", profile, dest)
            assert baseline == [(dest / f).read_bytes() for f in files]
        for path, src in manifests.items():
            path.write_text(src)
        print(host, "20 permutations, lock + instance verified", flush=True)


def invalid(profiles, root):
    profile = profiles / "v0.profile"
    pkg = profiles / "rv.pkg"
    fx = profiles / "fx.pkg"
    for path, old, new, error in [
        (profile, "offer wb write 1 0 queue 0", "", "no viable write"),
        (profile, "read 4", "read 2", "need 4"),
        (profile, "exclusive 0", "exclusive 0 async", "bridge"),
        (profile, "exclusive 0", "exclusive 0\noffer rf2 read 4 0 exclusive 0", "ambiguous"),
        (profile, "exclusive 0", "exclusive 0\nafter rf wb\nafter wb rf", "cycle"),
        (profile, "read 4", "read dynamic", "expected constant"),
        (profile, "cmd1", "cmd0", "occupied"),
        (profile, "install left rv.CFU0 fx.counter cmd0", "", "missing installation"),
        (profile, "use fx 1", "use fx 2", "mismatched package"),
        (fx, "add4 0 wait", "add4 0 fixed", "unstallable"),
        (pkg, "0000100b", "0000000b", "overlapping decode"),
        (pkg, "0000100b", "00000033", "V0 ALU"),
        (pkg, "2 command", "2 gpr", "incompatible"),
    ]:
        text = path.read_text()
        path.write_text(text.replace(old, new))
        message = run(ASSEMBLY, "generate", profile, root / "bad", failure=error)
        if error == "overlapping decode":
            assert message.count("rv.pkg:") == 2
        if error == "unstallable":
            assert message.count("v0.profile:") >= 3 and "fx.pkg:" in message
        path.write_text(text)


def x_check(out):
    drive = dict(v0="x", v1="0", rst="0", freeze="0", flush="0", wb_ready="1",
                 insn0=format(0x00300093, "032b"), pc0="0")
    steps = [dict(op="step", drive=dict(rst="1"), clocks=["clk"]),
             dict(op="step", drive=drive, read=["take0"])]
    trace = run(SYLC, "sim", "--interactive", "--package-root", "src",
                "--instance", "instance.json", "src/top.syl", cwd=out,
                input="".join(json.dumps(s) + "\n" for s in steps))
    assert json.loads(trace.splitlines()[-1])["values"]["take0"] == "x"
    (out / "x_test.sv").write_text("""
module test;
reg clk=0, rst=1;
wire take;
Bv0 cpu(.clk(clk),.rst(rst),.v0(1'bx),.v1(1'b0),.take0(take),.wb_ready(1'b1),
    .pc0(32'b0),.insn0(32'h00300093),.freeze(1'b0),.flush(1'b0));
initial begin
    #1 clk=1; #1 clk=0; rst=0; #1;
    if (take !== 1'bx) $fatal(1,"X lost in generated top");
    $finish;
end
endmodule
""")
    run("iverilog", "-g2012", "-s", "test", "-o", "x_test", "design.sv", "x_test.sv", cwd=out)
    run("vvp", "x_test", cwd=out)


def editor(root, profile):
    out = root / "build/v0"
    key = "rv.ADD4"
    source = "src/bindings/v0.syl"
    index = read(out / "origins.json")
    row = next(k for k, v in index["lines"][source].items() if key in v)
    location = read_location(profile, out, source, row)
    assert location[key]["file"] == "rv.pkg"
    plan = json.loads(run(ASSEMBLY, "explain", profile, key))
    assert len(plan["bindings"]) == 2
    script = root / "editor_test.vim"
    script.write_text(f"""
let g:assembly_profile = '{profile}'
let g:assembly_out = '{out}'
let g:assembly_bin = '{ASSEMBLY}'
source {LAB / 'tools/assembly/assembly.vim'}
edit {out / source}
call cursor({row}, 1)
AssemblyDefinition rv.ADD4
call assert_equal('rv.pkg', expand('%:t'))
call assert_equal({location[key]["line"]}, line('.'))
call assert_equal(['rv.ADD4'], AssemblyComplete(0, 'rv.A'))
AssemblyRename rv.ADD4 rv.SIMD
if !empty(v:errors) | cquit | endif
qa!
""")
    run("vim", "-Nu", "NONE", "-n", "-es", "-S", script)
    assert "rv.SIMD" in profile.read_text() and "rv.ADD4" not in profile.read_text()
    assert "rv.SIMD" in read_location(profile, out, source, row)
    run(ASSEMBLY, "verify", profile, out)
    run(ASSEMBLY, "rename", profile, out, "rv.SIMD", "rv.ADD4")
    return source, row


def read_location(profile, out, source, row):
    return json.loads(run(ASSEMBLY, "definition", profile, out, source, row))


def incremental(root, profile, source, row):
    out = root / "build/v0"
    prior = profile.read_text()
    stamp = (out / "design.sv").stat().st_mtime_ns
    profile.write_text("# moved lines\n" + prior)
    run(ASSEMBLY, "verify", profile, out, failure="stale")
    run(ASSEMBLY, "definition", profile, out, source, row, failure="stale")
    msg = run(ASSEMBLY, "build", profile, out)
    assert "reused binding" in msg and "reused RTL" in msg
    assert (out / "design.sv").stat().st_mtime_ns == stamp
    profile.write_text(prior + "offer syncRF read 4 1 exclusive 1\n")
    run(ASSEMBLY, "build", profile, out)
    assert "syncRF" in read(out / "plan.json")["services"]["read"]["rejected"]
    profile.write_text(prior.replace("read 4 0", "read 4 1"))
    msg = run(ASSEMBLY, "build", profile, out)
    assert "resolved binding" in msg and "reused RTL" not in msg
    assert "read +1" in read(out / "plan.json")["slots"]["pipe"]["schedule"]
    profile.write_text(prior)
    run(ASSEMBLY, "build", profile, out)


def downstream(root, profile):
    pkg = profile.with_name("mini.pkg")
    body = root / "extensions/mini.syl"
    pkg.write_text("""package mini 1
source extensions/mini.syl
op mini.XOR fe00707f 0000300b 2 gpr
unit mini.logic map extensions.mini.logic32 0 wait
""")
    body.write_text("map logic32(a: UInt<32>, b: UInt<32>) -> UInt<32> = a xor b\n")
    profile.write_text(profile.read_text() + """use mini 1
install extra mini.XOR mini.logic early0
install second mini.XOR mini.logic early1
""")
    out = root / "build/v0"
    run(ASSEMBLY, "build", profile, out, failure="changed dependency")
    run(ASSEMBLY, "lock", profile)
    run(ASSEMBLY, "build", profile, out)
    assert len(read(out / "plan.json")["slots"]) == 8
    body.write_text(body.read_text().replace("a xor b", "a or b"))
    run(ASSEMBLY, "verify", profile, out, failure="changed dependency")
    run(ASSEMBLY, "lock", profile)
    msg = run(ASSEMBLY, "build", profile, out)
    assert "reused binding" in msg and "reused RTL" not in msg
    pkg.write_text(pkg.read_text().replace("logic32", "missing"))
    run(ASSEMBLY, "lock", profile)
    diag = run(ASSEMBLY, "build", profile, out, failure="sylc check failed")
    assert "mini.pkg:" in diag, diag


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        profiles = install(root)
        profile = profiles / "v0.profile"
        permutations(root, profiles)
        invalid(profiles, root)
        x_check(root / "build/v0")
        incremental(root, profile, *editor(root, profile))
        downstream(root, profile)
        print("package, errors, editor, replay, incrementality, RTL and X checks passed")
