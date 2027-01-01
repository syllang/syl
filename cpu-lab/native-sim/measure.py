"""V2 Linux single-core SystemCore comparison. See MEASUREMENT.md."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import statistics
import subprocess
import sys
import time

from measure_stats import contrasts, interaction, label, paired, subsets

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
LIMIT = 150_000_000
BOOT = ("firmware.bin", "board.dtb", "Image", "rootfs.cpio")
IMAGES = BOOT + ("kernel.config", "init")
COUNTERS = "cycles retired traps bus writes pc shutdown compare checksum".split()
EXPECTED = {"true": (104366159, 18658585, 5412), "false": (85931043, 19152409, 5283)}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def write(path, data):
    path.write_text(json.dumps(data, indent=2, default=str, allow_nan=False) + "\n")


def read(path):
    return json.loads(path.read_text())


def inputs(images, files=IMAGES):
    return {file: digest(images / file) for file in files}


def output(*cmd):
    return subprocess.check_output(cmd, cwd=ROOT, text=True).strip()


def identity(binary):
    size = output("size", "-B", binary).splitlines()[1].split()
    return dict(path=str(binary), sha256=digest(binary), executable_bytes=binary.stat().st_size,
                text_bytes=int(size[0]))


def telemetry(cpu):
    paths = [cpu / "cpufreq" / "scaling_cur_freq", cpu / "cpufreq" / "scaling_governor",
             *cpu.glob("thermal_throttle/*count"),
             *Path("/sys/class/thermal").glob("thermal_zone*/temp"),
             *Path("/sys/class/hwmon").glob("hwmon*/temp*_input"),
             Path("/sys/fs/cgroup/cpu.stat")]
    data = {}
    for path in paths:
        try:
            data[str(path)] = path.read_text().strip()
        except OSError:
            pass
    return data


def run(folder, cmd, env, cpu):
    folder.mkdir(parents=True)
    cmd = list(map(str, cmd))
    before = telemetry(cpu)
    print(folder, flush=True)
    with (folder / "output.log").open("wb") as log:
        start = time.monotonic_ns()
        with subprocess.Popen(cmd, env=env, cwd=ROOT, stdout=log,
                              stderr=subprocess.STDOUT) as proc:
            _, status, usage = os.wait4(proc.pid, 0)
            wall = time.monotonic_ns() - start
            proc.returncode = os.waitstatus_to_exitcode(status)
    record = dict(command=cmd, returncode=proc.returncode, process_ns=wall,
                  peak_rss_kib=usage.ru_maxrss, user_seconds=usage.ru_utime,
                  system_seconds=usage.ru_stime, voluntary=usage.ru_nvcsw,
                  involuntary=usage.ru_nivcsw, before=before, after=telemetry(cpu))
    write(folder / "process.json", record)
    require(proc.returncode == 0, f"command failed in {folder}")
    return record


def validate(summary, kind, cache, mode, restart, profile, config, wall, held=False):
    s = summary
    expected = dict(engine=kind, cache=cache == "true", mode=mode, threads=1, init="zero",
                    assertions=True, raw_start=0, raw_end=0, finished=True, shutdown=0x5555)
    if kind == "cpu-jit":
        expected.update(phase=config["phase"], device=config["device"], fallback=None)
    for key, value in expected.items():
        require(key in s and type(s[key]) is type(value) and s[key] == value,
                f"wrong {key}: expected {value}, got {s.get(key)}")
    for key in COUNTERS + ["first_ns", "hot_ns"]:
        require(type(s[key]) is int and 0 <= s[key] < 1 << 64, f"invalid {key}")
    require(0 < s["first_ns"] <= s["hot_ns"] <= wall, "invalid clock")
    require(s["cycles"] > 0 and s["retired"] > 0, "empty trace")
    if not held:
        require(tuple(s[k] for k in COUNTERS[:3]) == EXPECTED[cache], "not frozen V2")
    require(s["restart"] is restart, "restart mismatch")
    if restart:
        require(0 < s["warmup_ns"] <= wall - s["hot_ns"], "restart timing")
    if kind == "cpu-jit":
        require(s["code_bytes"] > 0 and s["jit_edges"] == s["cycles"] and
                min(s["jit_ns"], s["frontend_ns"]) > 0 and
                0 < s["compile_ns"] == s["jit_ns"] + s["frontend_ns"] <= wall - s["hot_ns"],
                "missing native generation")
        require((isinstance(s["profile"], dict) and bool(s["profile"])) if profile
                else s["profile"] is None, "wrong profiling mode")
        require(sorted(s["opt"]) == config["opt"], "wrong JIT options")
        validate_plan(s, config, profile)
    return {key: s[key] for key in COUNTERS}


FLAGS = {"T02": "sparse", "T03": "bits", "T04": "lazy", "T06": "writeback", "T07": "dedup"}


SCHEDULES = {"reuse": {"T01"}, "pending": {"T01", "T02"}}


def request_plan(config):
    if config["phase"] == "full":
        return "full"
    for key in SCHEDULES:
        if key in config["opt"]:
            return key
    return "sparse-shared" if "sparse" in config["opt"] else "static"


def validate_plan(summary, config, profile):
    plan = request_plan(config)
    # Original S0 runners predate the request_plan and partition counter fields.
    if "request_plan" not in summary and plan not in SCHEDULES:
        return
    require(summary.get("request_plan") == plan, "unexpected request plan")
    if plan not in SCHEDULES and "pending_counts" not in summary:
        return
    hits, misses = summary["reuse_hits"], summary["reuse_fallbacks"]
    counts = summary["pending_counts"]
    require(len(counts) == 6 and all(type(x) is int and x >= 0 for x in [hits, misses, *counts]),
            "invalid schedule counters")
    cycles = summary["cycles"]
    require(hits + misses == (cycles if plan == "reuse" else 0), "reuse phase count mismatch")
    if profile and plan == "pending":
        total, requested, indexed, req_runs, full_runs, repeat = counts
        require(0 < requested <= total and indexed <= total and
                0 < req_runs <= cycles * requested and 0 < full_runs <= cycles * total and
                repeat <= min(req_runs, full_runs), "invalid pending activity")
    else:
        require(not any(counts), "unexpected pending instrumentation")


def feasible(names):
    if "T03" in names and "T02" not in names:
        return False
    if "reuse" in names and "T02" in names:
        return False
    return all(k not in names or deps <= names for k, deps in SCHEDULES.items())


def config_for(names):
    require(feasible(names), "incompatible schedule or missing dependency")
    return dict(phase="requests" if "T01" in names else "full",
                device="direct" if "T09" in names else "byte",
                opt=sorted([FLAGS[k] for k in names if k in FLAGS] +
                           [k for k in SCHEDULES if k in names]), active=sorted(names))


def configs(names, phase=None, schedules=()):
    if phase:
        if phase in SCHEDULES:
            return {"jit-" + phase: config_for(SCHEDULES[phase] | {phase, "T09"})}
        return {"jit-" + phase: dict(phase=phase, device="direct", opt=[], active=[])}
    names = set(names)
    require(feasible(names), "bits requires sparse")
    result = {label(s): config_for(s) for s in subsets(names) if feasible(s)}
    for key in schedules:
        base = SCHEDULES[key]
        require(base <= names, f"{key} requires {sorted(base)}")
        maximal = names - {"T02", "T03"} if key == "reuse" else names
        for group in [base, maximal]:
            for active in [group, group | {key}]:
                result[label(active)] = config_for(active)
    return result


def schedule_contrasts(names, chosen, schedules):
    groups = contrasts(names, chosen)
    for key in schedules:
        base = SCHEDULES[key]
        groups[key + "-conditional"] = [label(base), label(base | {key})]
        maximal = set(names) - {"T02", "T03"} if key == "reuse" else set(names)
        if maximal != base and chosen != maximal | {key}:
            groups[key + "-maximal"] = [label(maximal), label(maximal | {key})]
        if key in chosen:
            groups["drop-" + key] = [label(chosen - {key}), label(chosen)]
    return groups


def build(args, cache, name, folder):
    from verify_inputs import check_rtl

    build_dir = folder / "model"
    record = run(folder, ["bash", HERE / "build_verilator.sh", args.cpu_lab,
                          build_dir, cache, name, "--rtl-profile", "v2"], os.environ, args.core)
    manifest = read(build_dir / "manifest.json")
    require(manifest["variant"] == name and manifest["assertions"] is True
            and manifest["rtl_profile"] == "v2" and manifest["rtl"] == check_rtl(args.cpu_lab, "v2")
            and manifest["trace"] is False and manifest["threads"] == 1
            and manifest["cache"] is (cache == "true") and manifest["init"] == "zero"
            and manifest["sylc_sha256"] == digest(Path(os.environ["SYLC"])), "wrong model")
    if name == "pgo":
        require(manifest["training"]["images"] == inputs(args.train, BOOT), "wrong PGO input")
    # Inspect actual command ordering, including V2's default makefile override.
    flags = set()
    log = (build_dir / "build.log").read_text()
    if name == "lto":
        require(any("-flto" in line and re.search(r"-o VSystemCore(\s|$)", line)
                    for line in log.splitlines()), "missing LTO link flag")
    if name == "pgo":
        require("-fprofile-use=" in log, "missing PGO build")
    for line in log.splitlines():
        if "-c " in line and re.search(r"\sVSystemCore\S*\.cpp", line) and "__Slow" not in line:
            opts = re.findall(r"(?<!\S)-O(?:[0-3sgz]|fast)?(?=\s|$)", line)
            require(opts and "-march=native" in line, "model lacks native optimization")
            flags.add(opts[-1])
    require(flags and (name == "v2" or flags == ({"-Os"} if name == "os" else {"-O3"})),
            f"unexpected actual optimization flags {flags}, inspect build.log")
    executable = identity(build_dir / "rtl/obj_dir/VSystemCore")
    require(executable["sha256"] == manifest["executable_sha256"], "binary mismatch")
    return dict(**executable,
                build_ns=manifest["build_ns"], build_process_ns=record["process_ns"], build_peak_kib=record["peak_rss_kib"],
                effective=sorted(flags), opt_fast=manifest["opt_fast"],
                unoptflat=manifest["unoptflat"], variant=name)


class Trial:
    def __init__(self, args, cache, jit, verilator):
        self.args = args
        self.cache = cache
        self.folder = args.out / cache
        self.jit = jit
        self.verilator = verilator
        self.reference = None
        self.cold = {}

    def cold_start(self):
        for variant in self.args.variants:
            start = time.monotonic_ns()
            self.verilator[variant] = build(self.args, self.cache, variant,
                                            self.folder / "build" / variant)
            sample = self.sample(variant, "cold")
            sample["source_to_exit_ns"] = time.monotonic_ns() - start
            self.cold[variant] = sample
        for key in self.jit:
            start = time.monotonic_ns()
            sample = self.sample(key, "cold")
            sample["source_to_exit_ns"] = time.monotonic_ns() - start
            self.cold[key] = sample

    def sample(self, key, stage, mode="hot", restart=False, profile=False, perf=False):
        args = self.args
        dest = self.folder / stage / key
        config = self.jit.get(key, {})
        model = args.native if config else self.verilator[key]
        binary = Path(model["path"])
        require(digest(binary) == model["sha256"], "binary changed")
        cmd = [binary]
        env = os.environ.copy()
        if config:
            cmd.extend([args.cpu_lab, self.cache, config["phase"]])
            env["SYL_BOARD_DEVICE"] = config["device"]
            if config["opt"]:
                env["SYL_BOARD_OPT"] = ",".join(config["opt"])
        if restart:
            env["SYL_BOARD_RESTART"] = "1"
        if profile:
            env["SYL_BOARD_PROFILE"] = "1"
        if perf:
            cmd = ["perf", "stat", "-x,", "-e", args.perf, "--", *cmd]
        record = run(dest, [*cmd, args.images, dest, LIMIT, mode], env, args.core)
        summary = read(dest / "summary.json")
        wall = record["process_ns"]
        counts = validate(summary, "cpu-jit" if config else "verilator", self.cache, mode,
                          restart, profile, config, wall, bool(args.holdout))
        counts["uart"] = digest(dest / "uart.bin")
        if self.reference is None:
            self.reference = counts
        require(counts == self.reference, f"trace mismatch in {dest}")
        if mode == "hot":
            require(not any((dest / file).exists() for file in
                            ("chunks.txt", "events.bin", "raw.bin", "traps.bin")), "logging")
        hot = summary["hot_ns"]
        result = dict(path=str(dest), hot_ns=hot, first_ns=summary["first_ns"],
                      process_ns=wall, peak_rss_kib=record["peak_rss_kib"],
                      cycles_s=counts["cycles"] * 1e9 / hot,
                      retired_s=counts["retired"] * 1e9 / hot,
                      compile_ns=summary["compile_ns"] if config else model["build_ns"])
        if config:
            result.update(code_bytes=summary["code_bytes"], frontend_ns=summary["frontend_ns"],
                          jit_ns=summary["jit_ns"], request_plan=summary.get("request_plan"),
                          reuse_hits=summary.get("reuse_hits"),
                          reuse_fallbacks=summary.get("reuse_fallbacks"),
                          pending_counts=summary.get("pending_counts"))
        if profile:
            result.update(profile=summary["profile"], arithmetic_counts=summary.get("arithmetic_counts"))
        if stage == "cold":
            result["build_plus_process_ns"] = wall + model.get("build_ns", 0)
        return result

    def detail(self):
        for key in [*self.verilator, *self.jit]:
            self.sample(key, "detail", mode="detail")
        v, j = next(iter(self.verilator)), next(iter(self.jit))
        for left, right in [(k, j) for k in self.verilator] + [(v, k) for k in self.jit if k != j]:
            self.accept(left, right)

    def accept(self, left, right):
        detail = self.folder / "detail"
        checker = self.args.holdout or HERE / "test_accept.py"
        report = json.loads(output(sys.executable, checker, "check", self.args.images,
                                   self.cache, detail / left, detail / right))
        write(detail / f"{left}_{right}.json", report)
        require(report["passed"] is True and report["mode"] == "detail"
                and report["checksum"] == self.reference["checksum"]
                and report["cycles"] == self.reference["cycles"], "detail not accepted")

    def compare(self, stage, group):
        rows = []
        for i in range(13):
            order = group[::-1] if i % 2 else group
            row = {k: self.sample(k, f"{stage}/{i:02d}") for k in order}
            rows.append(row)
            if len(rows) in (7, 13):
                stats = paired(rows, *group) if len(group) == 2 else interaction(rows, group)
                write(self.folder / stage / f"stats-{len(rows)}.json", stats)
                if not stats["uncertain"]:
                    break
        return dict(stats=stats, samples=rows)

    def execute(self):
        args = self.args
        if not args.holdout and not args.pilot:
            self.cold_start()
        self.detail()
        keys = [*self.verilator, *self.jit]
        tune = [{k: self.sample(k, "tune0") for k in keys}]
        report = dict(verilator=self.verilator, jit=self.jit, counters=self.reference, tuning=tune, cold=self.cold)
        if args.pilot:
            if args.profile:
                report["profiles"] = {k: self.sample(k, "profile", profile=True) for k in self.jit}
            return report
        tune.append({k: self.sample(k, "tune1") for k in reversed(keys)})

        def fastest(options):
            return min(options, key=lambda k: (statistics.median(t[k]["hot_ns"] for t in tune), k))

        v, j = fastest(self.verilator), fastest(self.jit)
        report["selected"] = [v, j]
        write(self.folder / "selection.json", report)
        report["primary"] = self.compare("primary", [v, j])
        report["restart"] = {k: self.sample(k, "restart", restart=True) for k in [v, j]}
        if args.profile:
            report["profile"] = self.sample(j, "profile", profile=True)
            if args.schedules:
                report["schedule_profiles"] = {
                    k: self.sample(k, "profile", profile=True) for k, c in self.jit.items()
                    if k != j and request_plan(c) in SCHEDULES
                }
            if args.perf:
                report["perf"] = {k: self.sample(k, "perf", perf=True) for k in [v, j]}
        if args.ablate:
            chosen = set(self.jit[j]["active"])
            groups = schedule_contrasts(args.techniques, chosen, args.schedules)
            # T03 cannot run outside T02. Record its conditional effect explicitly.
            if "T03" in args.techniques:
                groups["T03-given-T02"] = [label(["T02"]), label(["T02", "T03"])]
            # Cover drop-one sets outside the initial tuning matrix using fresh
            # detail + warmup, without changing the already locked optimum.
            for k in sorted(set().union(*groups.values()) - self.jit.keys()):
                names = set(k.removeprefix("jit-").split("+"))
                if not feasible(names):
                    continue
                self.jit[k] = config_for(names)
                self.sample(k, "detail", mode="detail")
                self.accept(v, k)
                self.sample(k, "ablation/warmup")
            missing = {n: g for n, g in groups.items() if not set(g).issubset(self.jit)}
            report["infeasible"] = missing
            report["ablation"] = {n: self.compare("ablation/" + n, g)
                                  for n, g in groups.items() if n not in missing}
        report["shared_sparse_request_entry"] = [
            k for k, c in self.jit.items() if request_plan(c) == "sparse-shared"
        ]
        return report


def prepare(args):
    from verify_inputs import check, check_rtl

    rtl = check_rtl(args.cpu_lab, "v2")
    if args.holdout:
        prior = read(args.selection)
        require(prior["kind"] == "V2" and not prior["pilot"], "need completed V2 report")
        require(prior["rtl_profile"] == "v2" and prior["rtl"] == rtl, "different V2 sources")
        require(any(prior["images"][k] != digest(args.images / k) for k in BOOT), "holdout equals tuning image")
    else:
        prior = None
        check(args.images, "images.sha256")
    if args.train:
        require(inputs(args.train, BOOT) != inputs(args.images, BOOT), "PGO training on evaluation images")
        os.environ["SIM_TRAIN_IMAGES"] = str(args.train)
    os.chdir(ROOT)
    os.sched_setaffinity(0, {args.cpu})
    require(os.sched_getaffinity(0) == {args.cpu}, "could not pin")
    args.core = Path(f"/sys/devices/system/cpu/cpu{args.cpu}")
    args.out.mkdir(parents=True)
    # Same known compilation environment for all runs. A new model build never
    # reuses a prior obj_dir. Cargo caches the compiler and runner tools only.
    for key in list(os.environ):
        if key.startswith(("SYL_", "CARGO_PROFILE_", "CARGO_ENCODED_", "RUSTC_WRAPPER",
                           "RUSTC_WORKSPACE_WRAPPER", "VERILATOR_", "CCACHE_")) or key in {
                "LD_PRELOAD", "LD_AUDIT", "MAKEFLAGS", "MAKEFILES", "CXXFLAGS", "CFLAGS",
                "CPPFLAGS", "OPT_FAST", "OPT_SLOW", "LDFLAGS", "RUSTFLAGS", "CXX", "CC"}:
            del os.environ[key]
    os.environ.update(RUSTFLAGS="-C target-cpu=native", CCACHE_DISABLE="1", SIM_BUILD_JOBS="1")
    if not args.train:
        os.environ.pop("SIM_TRAIN_IMAGES", None)
    args.perf = None
    if args.profile and shutil.which("perf"):
        events = "cycles,instructions,branches,branch-misses,cache-misses"
        probe = subprocess.run(["perf", "stat", "-e", events, "--", "true"],
                               stderr=subprocess.PIPE, text=True)
        (args.out / "perf-probe.log").write_text(probe.stderr)
        if probe.returncode == 0 and "<not supported>" not in probe.stderr:
            args.perf = events
    git = output("git", "rev-parse", "HEAD")
    dirty = output("git", "status", "--porcelain", "--untracked-files=normal")
    require(not dirty or args.pilot, "formal measurement requires clean checkout")
    if prior:
        require(prior["git"] == git, "different simulator revision")
    report = dict(kind="holdout" if prior else "V2", pilot=args.pilot, git=git, dirty=dirty,
                  argv=sys.argv, images=inputs(args.images), rtl_profile="v2", rtl=rtl,
                  train=inputs(args.train, BOOT) if args.train else None,
                  host=platform.platform(), hostname=platform.node(), cpu=args.cpu,
                  topology={name: (args.core / "topology" / name).read_text().strip()
                            for name in ["core_id", "physical_package_id", "thread_siblings_list"]},
                  cpuinfo=output("lscpu"), perf=args.perf, rustflags=os.environ["RUSTFLAGS"],
                  tools={k: output(k, "--version") for k in ["rustc", "cargo", "verilator", "g++"]},
                  checker=digest(args.holdout or HERE / "test_accept.py"),
                  script=digest(Path(__file__)), start_ns=time.time_ns(), cases={})
    if prior:
        require(prior["hostname"] == report["hostname"] and prior["cpu"] == args.cpu
                and prior["tools"] == report["tools"] and prior["topology"] == report["topology"], "different host, CPU or tools")
        require(prior["train"] != inputs(args.images, BOOT), "holdout is PGO training data")
        args.native = prior["native"]
        report["selection"] = digest(args.selection)
    else:
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
        os.environ["CARGO_TARGET_DIR"] = str(target)
        run(args.out / "tools", ["cargo", "build", "--release", "--locked", "-vv",
                                 "-p", "sylc", "-p", "syl-linux-board"], os.environ, args.core)
        os.environ["SYLC"] = str(target / "release/sylc")
        args.native = identity(target / "release/syl-linux-board")
        report["sylc"] = identity(Path(os.environ["SYLC"]))
    report["native"] = args.native
    write(args.out / "environment.json", report)
    return prior, report


def main(args):
    from verify_inputs import check_rtl

    prior, report = prepare(args)
    for cache in args.cache:
        if prior:
            case = prior["cases"][cache]
            v, j = case["selected"]
            verilator = {v: case["verilator"][v]}
            jit = {j: case["jit"][j]}
        else:
            verilator = {v: build(args, cache, v, args.out / cache / "build" / v)
                         for v in args.variants if args.pilot}
            jit = configs(args.techniques, args.phase, args.schedules)
        result = Trial(args, cache, jit, verilator).execute()
        require(report["images"] == inputs(args.images) and
                report["rtl"] == check_rtl(args.cpu_lab, "v2"), "inputs changed")
        require(report["git"] == output("git", "rev-parse", "HEAD"), "revision changed")
        if args.train:
            require(report["train"] == inputs(args.train, BOOT), "training images changed")
        write(args.out / cache / "result.json", result)
        report["cases"][cache] = result
    if args.small:
        script = ROOT / "crates/syl_sim/examples/bench_single_trace/run.py"
        # run.py resolves its binary from ./target. Do not run a stale example.
        run(args.out / "example", ["cargo", "build", "--release", "--locked", "-p",
                                   "syl_sim", "--example", "bench_single_trace",
                                   "--target-dir", ROOT / "target"], os.environ, args.core)
        run(args.out / "seeded", [sys.executable, script, args.out / "seeded.json",
                                  "--cpu", args.cpu], os.environ, args.core)
        rows = read(args.out / "seeded.json")["rows"]
        require(len(rows) == 104, "incomplete seeded tests")
    report["end_ns"] = time.time_ns()
    write(args.out / "report.json", report)


def parse():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ["cpu_lab", "images", "out"]:
        parser.add_argument(key, type=Path)
    parser.add_argument("--cpu", type=int, required=True)
    parser.add_argument("--pilot", action="store_true")
    parser.add_argument("--profile", action="store_true")
    parser.add_argument("--small", action="store_true")
    parser.add_argument("--ablate", action="store_true")
    parser.add_argument("--holdout", type=Path, help="independent detail checker for new input")
    parser.add_argument("--selection", type=Path, help="completed V2 report.json")
    parser.add_argument("--train", type=Path, help="independent PGO training images")
    parser.add_argument("--cache", nargs="+", choices=["true", "false"], default=["true", "false"])
    parser.add_argument("--variants", nargs="+", choices=["v2", "o3", "os", "lto", "pgo"])
    parser.add_argument("--phase", choices=["full", "requests", *SCHEDULES])
    parser.add_argument("--schedules", nargs="+", choices=list(SCHEDULES), default=[])
    parser.add_argument("--techniques", nargs="+", choices=["T01", *FLAGS, "T09"],
                        default=["T01", "T09"])
    args = parser.parse_args()
    defaults = ["v2", "o3", "os", "lto"]
    args.variants = args.variants or (["v2"] if args.pilot else defaults.copy())
    if args.train and "pgo" not in args.variants:
        args.variants.append("pgo")
    require(("pgo" in args.variants) == bool(args.train), "pgo requires --train")
    require(bool(args.holdout) == bool(args.selection), "supply --holdout and --selection together")
    require(not args.holdout or not (args.small or args.ablate or args.train or args.phase or args.schedules),
            "holdout uses frozen settings")
    require(not args.ablate or not args.pilot, "ablation requires paired measurements")
    require(not (args.phase and args.schedules), "choose a pilot phase or a schedule matrix")
    if not args.holdout:
        configs(args.techniques, args.phase, args.schedules)
    for values in [args.techniques, args.variants, args.cache, args.schedules]:
        require(len(values) == len(set(values)), "duplicate configuration")
    if not args.pilot:
        require(set(args.cache) == {"true", "false"} and not args.phase and
                set(defaults).issubset(args.variants), "use --pilot for partial coverage")
    for key in ("cpu_lab", "images", "out", "holdout", "selection", "train"):
        if value := getattr(args, key):
            setattr(args, key, value.resolve())
    return args


if __name__ == "__main__":
    main(parse())
