"""Check the recorded inputs, executables and evidence of a compiler retest."""

from pathlib import Path
import json

from meter import digest
from physical_reuse import require, reused_measurements, route_identity


def read(path):
    return json.loads(path.read_bytes())


def compatible_hosts(before, after, base, native):
    fields = ("platform", "cpu", "python", "affinity", "elapsed_boundary")
    require(all(before[key] == after[key] for key in fields), "measurement host changed")
    old_tools, new_tools = before["tools"], after["tools"]
    compilers = {
        "SYLC": {"path": str(base), "sha256": digest(base)},
        "SYLC_C": {"path": str(native), "sha256": digest(native)},
    }
    require(all(new_tools.get(key) == value for key, value in compilers.items()),
            "patched executable identities differ from the requested binaries")
    common = ("ASSEMBLY", "YOSYS", "NEXTPNR_ECP5", "IVERILOG", "VVP")
    require(all(key in old_tools and old_tools[key] == new_tools.get(key) for key in common),
            "common tools changed")
    require(
        {key: value for key, value in before["environment"].items() if key not in compilers}
        == {key: value for key, value in after["environment"].items() if key not in compilers},
        "noncompiler measurement environment changed",
    )


def trial_rows(result, name, candidate, patched=False):
    for index in range(1, 8):
        folder = result / name / f"{index:03d}-{candidate}"
        record = read(folder / "trial.json")
        design = folder / "inputs/trial"
        require(record["ok"], f"invalid measured trial {folder}")
        fields = ["metrics.json", "workload.json", "comparison.json", "native.jsonl", "rtl/sv.jsonl"]
        if patched:
            fields.extend(["rtl/report.json", "physical-evidence.json", "endpoint.json", "design.sv"])
        require(
            all(digest(design / name) == record["outputs"].get("trial/" + name) for name in fields),
            f"unsealed or altered evidence in {folder}",
        )
        require(record["metrics"] == read(design / "metrics.json"), f"altered metrics in {folder}")
        yield record, design


def validate_capture(old, new, compiler_key, former_tools, current_tools):
    _, old_dir = old
    record, new_dir = new
    former, current = (read(directory / "workload.json") for directory in (old_dir, new_dir))
    require(former["compiler_sha256"] == former_tools[compiler_key]["sha256"]
            and current["compiler_sha256"] == current_tools[compiler_key]["sha256"],
            "per-trial compiler does not match its batch")
    fields = ("candidate", "host", "variant", "seed", "config")
    require(all(former[key] == current[key] for key in fields), "per-trial workload inputs changed")
    require(record["metrics"]["native_ms"] == current["native_seconds"] * 1e3
            and record["metrics"]["rtl_sim_ms"] == current["rtl_seconds_including_build"] * 1e3,
            "patched simulation timings disagree")
    evidence = read(new_dir / "physical-evidence.json")
    sample = old_dir.parents[1]
    require(Path(evidence["previous_trial"]).resolve() == sample, "wrong predecessor trial")
    top = read(new_dir / "rtl/report.json")["top"]
    rows = [json.loads(line) for line in (new_dir / "rtl/sv.jsonl").read_text().splitlines()]
    yosys, nextpnr = (current_tools[key]["path"] for key in ("YOSYS", "NEXTPNR_ECP5"))
    reused, expected = reused_measurements(
        sample, new_dir, top, current["config"], current["seed"], rows, yosys, nextpnr,
    )
    timings = {"synth_ms", "ecp5_synth_ms", "route_ms"}
    if reused is not None:
        require(evidence == expected and not (timings & record["metrics"].keys()),
                "cited evidence identity or phase timing is inconsistent")
        require(all(record["metrics"].get(name) == value for name, value in reused.items()),
                "cited numerical values differ from the earlier report")
    else:
        files = ("design.sv", "xc7/mapped.json", "xc7/tool.json", "ecp5/report.json", "ecp5/tools.json")
        require(evidence == {**expected, "current_files": {name: digest(new_dir / name) for name in files}},
                "fresh physical evidence or explanation is inconsistent")
        require(timings <= record["metrics"].keys(), "fresh mapping omitted physical timings")
        route_identity(new_dir, top, yosys, nextpnr, current["seed"])
        rtl_sha = digest(new_dir / "design.sv")
        require(all(read(new_dir / name)["rtl_sha256"] == rtl_sha
                    for name in ("xc7/tool.json", "ecp5/tools.json")),
                "fresh physical tools reported a different RTL digest")
    return evidence["mode"]
