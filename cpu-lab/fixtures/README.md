# CPU laboratory baseline

Use the Syl revision from [baseline.lock.json](baseline.lock.json) to build the compiler, and run the commands below from the workspace root with an absolute path to that compiler. The lock records four input lines: Syl, archived Parallax RTL, regenerated Parallax source and VexiiRiscv. The Parallax lines share a source commit and have different queue depths. The lock also identifies the separate multiclock compiler.

```bash
git worktree add --detach /path/to/syl-baseline 0296e999fab1fe3707815d49e243b5d4b457bf2b
cargo build --locked --manifest-path /path/to/syl-baseline/Cargo.toml -p sylc
export SYLC=/path/to/syl-baseline/target/debug/sylc
export LIMI=/path/to/pinned/limi
export VEXII=/path/to/pinned/VexiiRiscv
work=$(mktemp -d)

bash cpu-lab/tests/fixtures/s0_test.sh --native --waves "$work/rv32"
SYNTH=1 bash cpu-lab/tests/fixtures/prf/run_test.sh "$LIMI/soc/CoreNSCSCC.v"
python3 -IB cpu-lab/tests/fixtures/tables_test.py
python3 -IB cpu-lab/tests/fixtures/s3_test.py "$work/s3"
python3 -IB cpu-lab/tests/fixtures/lock_test.py \
    --limi "$LIMI" --vexii "$VEXII" --s0 "$work/rv32" --s3 "$work/s3"
```

The lock checker also supports running from a Syl source archive with `--syl-repo PATH` to supply Git metadata alongside the local archived Cargo.lock. The fixture runner accepts an archived limi source directory and verifies the pinned assets. A Git checkout additionally verifies the commit and tree. VexiiRiscv verification expects both pinned submodules. Pass `--vexii-out PATH` to also verify the six generated reference RTL and firmware inputs. Pass `--limi-scala PATH` to verify the separately regenerated Parallax RTL, UART and predictor assets. The primary reference-specific generation and simulation commands are recorded in the lock.

## S0

The RV32IM core runs the repository's differential suite with the sequential ISA reference, eager and randomized bus readiness, and optional four-state replay of each compared Verilator run. GPR retirement, synchronous terminal traps and memory transactions are observed. The core resets to PC zero with zeroed GPRs. The SoC adds a 4 KiB boot ROM, firmware and MMIO. ROM images are assembled before the run. The lock pins all 88 binary replay inputs as a single manifest hash plus the four boot ROM file digests. Keep each program's binary and waveforms with `--waves`. The skid plan checks backpressure, payload stability and ordered transfer. AXI DMA runs reachability witnesses and an unbounded safety property under the existing bench contract.

## S1

The seed checks 64×32, 8 combinational reads and 5 independently driven write requests. It takes the limi reference directly from the locked RTL at run time and tests that reference, emitted Syl RTL and the same independent input oracle in Icarus. The native reference simulator runs the same oracle. The sample covers two synchronous resets, all five writes in a cycle, hardwired p0, same-address read/write sampled before and after the rising edge, and both idle and active write ports. Each of the ten unordered port pairs collides at both p0 and p33. The native simulator must reject all twenty collision stimuli. The small 8×32 2R1W test checks two combinational channels and two registered channels sharing the same read addresses, with enable, reset and old-value-on-write semantics. Optional synthesis applies the same xc7 flow to the extracted and emitted 8R5W implementations. The CoreNSCSCC elaboration step uses an explicitly behavioral six-cycle multiplier.

## S2

The table workload performs indexed ROB updates and reads, a parallel LQ tag query and parallel IQ wake matches with replacement priority on a wake/refill edge. Each geometry starts with reset. The replay fills the tables, wakes multiple matching rows together, wraps all slots, applies a second reset and covers random selections and invalidations. There are 512 rising edges with before/after snapshots. The test emits ordinary Syl RTL and measures Yosys generic cell count and combinational path length after `proc; opt; techmap; opt`. RSS comes from Linux `wait4` in KiB. The checked-in Syl source fixes 16/32/8 rows. The script derives the 32/64/16 case by changing only its three constants because the baseline compiler rejects dynamic ROB reads through the generic-array form.

## S3

[s3.json](s3.json) freezes the single-channel, asymmetric dual-channel, frozen divide and two-instance counted-CFU inputs. `s3_test.py` generates raw little-endian images and an independent architectural oracle for trace comparison. Its output contains the image SHA-256, default controls, triggered control schedules, required observations and oracle. Adapters start at PC zero and issue in program order. An event-relative drive applies on the next rising edge for the given duration. `issue` is the edge that dispatches the matching PC to its execution unit. `cfu_command` is the command handshake for the matching PC. The `reset` event is the sole initial reset edge. Generate and check output hashes during W0. Actual execution against A/B/C or a product core requires a corresponding adapter and is a separate result.

## This replay environment

The recorded replay used x86-64 Linux, Rust/Cargo 1.96.0, Python 3.14.7, Clang/LLD 22.1.8, Icarus Verilog 14.0 development revision `gc9ed76463`, Verilator 5.053 development revision `g270c528af`, and Yosys 0.69+59 `d85872386`. Other builds may reproduce behavior with a different mapped resource count.
