"""Reproduce OOC timing on the exact compiled long-test RTL. Linux only."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import shutil
import signal
import subprocess
import time

HERE = Path(__file__).resolve().parent
MIN_KIB = 8 * 1024 * 1024


def sha(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def save(path, obj):
    path.write_text(json.dumps(obj, indent=2) + "\n")


def available():
    rows = Path("/proc/meminfo").read_text().splitlines()
    return int(next(line for line in rows if line.startswith("MemAvailable:")).split()[1])


def limit():
    _, maximum = resource.getrlimit(resource.RLIMIT_AS)
    resource.setrlimit(resource.RLIMIT_AS, (16_000_000 * 1024, maximum))


def critical(log):
    # A negative timing result is a measurement. Keep the routed reports
    # and return code 2 for it. A rejected constraint invalidates the job.
    return any("CRITICAL WARNING:" in line and "[Timing 38-282]" not in line
               for line in log.splitlines())


def run(directory, name, command):
    log = directory / (name + ".log")
    if available() < MIN_KIB:
        raise MemoryError("less than 8 GiB available before " + name)
    start = time.monotonic()
    with log.open("w") as output:
        print(*command, file=output, flush=True)
        child = subprocess.Popen(command, cwd=directory, preexec_fn=limit, start_new_session=True,
                                 stdout=output, stderr=subprocess.STDOUT)
        try:
            while child.poll() is None:
                if name == "implement" and critical(log.read_text(errors="replace")):
                    raise ValueError(f"critical implementation warning, see {log}")
                if available() < MIN_KIB:
                    raise MemoryError("less than 8 GiB available during " + name)
                try:
                    child.wait(timeout=.25)
                except subprocess.TimeoutExpired:
                    pass
        finally:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGTERM)
                try:
                    child.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait()
    if child.returncode:
        raise RuntimeError(f"{name} failed ({child.returncode}), see {log}")
    return time.monotonic() - start


def stage(profile, dest, xilinx):
    config = json.loads((profile / "configuration.json").read_text())
    for source, expected in config["sources"].items():
        if sha(profile/source) != expected:
            raise ValueError(f"stale source: {source}")
    rtl, top = profile / "rtl", config["top"]
    names = (rtl / "filelist.f").read_text().splitlines()
    if not re.fullmatch(r"\w+", top) or len(names) != len(set(names)) or set(names) != set(config["rtl"]):
        raise ValueError("invalid RTL file list")
    for name in names:
        if not re.fullmatch(r"\w+\.sv", name) or sha(rtl/name) != config["rtl"][name]:
            raise ValueError(f"stale RTL: {name}")
        shutil.copyfile(rtl/name, dest/name)
    script = ["read_verilog -sv -defer -DSYNTHESIS " + " ".join(names),
              f"hierarchy -check -simcheck -top {top}", "proc", "flatten", "tribuf -logic", "opt",
              "select -assert-none t:$dlatch", "check -assert"]
    if xilinx:
        script += ["memory_dff", "opt", "write_verilog -noattr normalized.v"]
        (dest/"clock.xdc").write_text(
            "create_clock -name clk -period 6.667 [get_ports clk]\n"
            "set_input_delay -clock clk 0.0 [get_ports -filter {DIRECTION == IN && NAME != clk}]\n"
            "set_output_delay -clock clk 0.0 [all_outputs]\n")
        shutil.copyfile(HERE/"route.tcl", dest/"route.tcl")
    else:
        script += [f"synth_ecp5 -top {top} -json synthesis.json", "check -assert"]
        (dest/"clock.sdc").write_text("create_clock -name clk -period 40 [get_ports clk]\n")
    (dest/"prepare.ys").write_text("\n".join(script)+"\n")
    return config


def vivado(folder):
    if critical((folder/"vivado.log").read_text()):
        raise ValueError("critical implementation warning")
    util = (folder/"util.rpt").read_text()
    route = (folder/"route.rpt").read_text()
    def number(label):
        return float(re.search(r"\|\s*" + label + r"\s*\|\s*([0-9.]+)", util)[1])
    def nets(label):
        return int(re.search("of " + label + r"\.+\s*:\s*(\d+)", route)[1])
    if (nets("nets with routing errors") or not nets("routable nets")
            or nets("fully routed nets") != nets("routable nets")):
        raise ValueError("routing incomplete")
    paths = {row.split()[0]: float(row.split()[1])
             for row in (folder/"critical.txt").read_text().splitlines()}
    return dict(device="xc7a200tfbg676-2", period_ns=6.667,
                lut=number("Slice LUTs"), ff=number("Register as Flip Flop"),
                bram=number("Block RAM Tile"), dsp=number("DSPs"),
                setup_slack_ns=paths["max"], hold_slack_ns=paths["min"])


def ecp5(folder):
    report = json.loads((folder/"report.json").read_text())
    if set(report["fmax"]) != {"clk"}:
        raise ValueError("expected one constrained clock")
    freq = report["fmax"]["clk"]
    if freq["constraint"] != 25 or not freq["achieved"] > 0:
        raise ValueError("missing clock constraint or timing")
    util = report["utilization"]
    return dict(device="LFE5U-85F-8CABGA756", period_ns=40,
                lut=util["TRELLIS_COMB"]["used"], ff=util["TRELLIS_FF"]["used"],
                bram=util["DP16KD"]["used"], dsp=util["MULT18X18D"]["used"],
                setup_slack_ns=40 - 1000/freq["achieved"], hold_slack_ns=None)


def workload(profile):
    metadata = json.loads((profile/"run-0"/"run.json").read_text())
    for name, expected in metadata["sha256"].items():
        if sha(profile/"run-0"/name) != expected:
            raise ValueError(f"unverified long-run input {name}")
    row = json.loads((profile/"run-0"/"stats.json").read_text())
    if (not row["drained"] or row["unmatched"] or row["retired"] != metadata["requested"]
            or row["event_bytes"] != row["retired"] * 10
            or row["cycles"] != (profile/"run-0"/"inputs.bin").stat().st_size):
        raise ValueError("unverified long-test statistics")
    return dict(ipc=row["retired"]/row["cycles"], retired=row["retired"],
                cycles=row["cycles"], seed=metadata["seed"], image=metadata["sha256"]["image.bin"])


def physical(profile, dest, backend):
    dest.mkdir(parents=True)
    xilinx = backend == "vivado"
    config = stage(profile, dest, xilinx)
    clock = dest/("clock.xdc" if xilinx else "clock.sdc")
    meta = dict(profile=config["profile"], top=config["top"], params=config["params"],
                rtl=config["rtl"], clock_sha256=sha(clock), backend=backend,
                build_sha256=sha(profile/"configuration.json"),
                yosys=subprocess.check_output(["yosys","-V"], text=True).strip())
    save(dest/"job.json", meta)
    meta["preparation_seconds"] = run(dest, "prepare", ["yosys", "-s", "prepare.ys"])
    if xilinx:
        cmd = ["vivado", "-mode", "batch", "-nojournal", "-source", "route.tcl",
               "-tclargs", config["top"]]
    else:
        cmd = ["nextpnr-ecp5", "--85k", "--package", "CABGA756", "--speed", "8",
               "--out-of-context", "--json", "synthesis.json", "--report", "report.json",
               "--sdc", "clock.sdc", "--seed", "2026", "--timing-allow-fail", "--threads", "1"]
    meta["command"] = cmd
    meta["tools_sha256"] = {exe: sha(Path(shutil.which(exe))) for exe in ("yosys", cmd[0])}
    meta["prepare_sha256"] = sha(dest/"prepare.ys")
    if not xilinx:
        meta["pnr_seed"] = 2026
        meta["synthesis_seconds"] = meta["preparation_seconds"]
        meta["netlist_sha256"] = sha(dest/"synthesis.json")
    save(dest/"job.json", meta)
    meta["implementation_seconds"] = run(dest, "implement", cmd)
    meta.update(vivado(dest) if xilinx else ecp5(dest))
    if not xilinx:
        meta["place_route_seconds"] = meta["implementation_seconds"]
        meta["report_sha256"] = sha(dest/"report.json")
    meta["setup_met"] = meta["setup_slack_ns"] >= 0
    meta["hold_checked"] = meta["hold_slack_ns"] is not None
    meta["estimated_setup_mhz"] = 1000/(meta["period_ns"] - meta["setup_slack_ns"])
    if xilinx:
        meta["version"] = (dest/"vivado.log").read_text().splitlines()[1].lstrip("# ")
    else:
        meta["version"] = subprocess.check_output(["nextpnr-ecp5", "--version"],
                                                   stderr=subprocess.STDOUT, text=True).strip()
    if (profile/"summary.json").is_file():
        meta.update(workload(profile))
        meta["estimated_setup_mips"] = meta["ipc"] * meta["estimated_setup_mhz"]
    save(dest/"result.json", meta)
    print(json.dumps(meta))
    if not meta["setup_met"] or (meta["hold_checked"] and meta["hold_slack_ns"] < 0):
        raise SystemExit(2)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("profile", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--backend", choices=["vivado","ecp5"], required=True)
    args = parser.parse_args()
    try:
        physical(args.profile.resolve(), args.out.resolve(), args.backend)
    except Exception as exc:
        if args.out.is_dir() and not isinstance(exc, FileExistsError):
            save(args.out/"failed.json", dict(error=str(exc)))
        raise
