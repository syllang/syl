"""Isolated upstream experiment. Never write back or count as reference parity."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import shutil
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from run_test import prepare, run, reference, MODEL, HERE, check


def experiment(rtl, depth, omit):
    # Restrict each hypothesis to the expected number of occurrences.
    changes = {
        "response": (
            r"(StoreRingBufferPlugin_logic_storage_slotsReg_\d+_waitRsp <= "
            r"StoreRingBufferPlugin_logic_)flush_pipeline_latched_(slotsNext_\d+_waitRsp;)",
            r"\1\2", depth),
        "zero": (
            "assign AguPlugin_logic_bypassFlow_valid = io_output_combStage_stage_valid;",
            "assign AguPlugin_logic_bypassFlow_valid = io_output_combStage_stage_valid"
            " && (AguPlugin_logic_bypassFlow_payload_physRegIdx != 0);", 1),
        "fifo": (
            r"\.io_flush\s+\(1'b0\s+\), //i\s+\.io_occupancy\s+"
            r"\(LsuEU_LsuEuPlugin_hw_aguPort_output_fifo_io_occupancy",
            ".io_flush(ROBPlugin_aggregatedFlushSignal_valid_regNext),\n    "
            ".io_occupancy(LsuEU_LsuEuPlugin_hw_aguPort_output_fifo_io_occupancy", 1),
        "empty": (
            r"if\(StoreRingBufferPlugin_logic_state_update_becomingFull\) begin",
            "if(StoreRingBufferPlugin_logic_state_update_becomingFull || "
            "StoreRingBufferPlugin_logic_state_update_becomingEmpty) begin", 2),
    }
    for name, (pattern, replacement, expected) in changes.items():
        if name == omit:
            continue
        rtl, count = re.subn(pattern, replacement, rtl)
        if count != expected:
            raise ValueError(f"{name}: expected {expected} sites, found {count}")
    return rtl


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--limi", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--scala-soc", type=Path)
    p.add_argument("--omit", choices=("response", "zero", "fifo", "empty"))
    args = p.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True)
    limi = args.limi.resolve()
    host, tx, memory = prepare(limi / "supervisor_la/kernel/kernel.bin", out)
    files = reference(out, limi, 256)
    src = limi / "soc"
    if args.scala_soc:
        src = args.scala_soc.resolve()
        for binary in src.glob("CoreNSCSCC.v_*.bin"):
            shutil.copyfile(binary, out / binary.name)
    core = src / "CoreNSCSCC.v"
    depth = 16 if args.scala_soc else 8
    original = core.read_text()
    modified = experiment(original, depth, args.omit)
    (out / "experiment.v").write_text(modified)
    manifest = dict(diagnostic=True, omitted=args.omit, store_depth=depth, divisor=256,
                    source_sha256=sha256(core.read_bytes()).hexdigest(),
                    experiment_sha256=sha256(modified.encode()).hexdigest())
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2)+"\n")
    run(out, "verilator", "-j", "1", "--binary", "--timing", "-Wno-fatal",
        "--top-module", "system_test", "-MAKEFLAGS", "OPT_FAST=-O0",
        HERE / "system_test.sv", MODEL, *files[:-2], "experiment.v", files[-1], log="build.log")
    run(out, "./obj_dir/Vsystem_test", "+div=256", f"+nhost={len(host)}",
        f"+ntx={len(tx)}", log="run.log")
    result = check(out, host, tx, memory)
    (out / "experimental.json").write_text(json.dumps({**manifest, **result}, indent=2)+"\n")
    print("Modified RTL only", result["stats"], result["memory_sha256"])


if __name__ == "__main__":
    main()
