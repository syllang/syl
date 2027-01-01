# Compiled retirement regression

Run on Linux with procfs, Python 3.10+, a release `sylc`, Verilator 5,
GNU make and a C++17 compiler. Use a fresh output directory outside any
input tree. The default run uses the manual CPU bindings. It needs the
CPU lab cores, packages, extensions and public Python oracle. The optional
event export also needs `cpu-lab/events`.

```sh
python3 -IB cpu-lab/tests/long/run_test.py --out /tmp/retire --sylc /path/to/sylc
python3 -IB cpu-lab/tests/long/replay_test.py /tmp/retire/dual/run-0
python3 -IB cpu-lab/tests/long/replay_test.py /tmp/retire/ooo/flip --sylc /path/to/sylc
python3 -IB cpu-lab/tests/long/trace_test.py /tmp/retire/ooo --out /tmp/ooo-events
python3 -IB cpu-lab/events replay /tmp/ooo-events/prefix
python3 -IB cpu-lab/tests/long/mutation_test.py --out /tmp/bad-product --sylc /path/to/sylc
```

For one profile pass `--profile dual` etc. For a short smoke test use
`--count 4096 --runs 1`. Each manual control uses `--seed 17 --count 1000000
--runs 7`. All repetitions use identical stimuli so the runner can detect
nondeterminism in both tapes. Change the seed and output directory to vary
the program. To swap in another installation pass `--binding ROOT`, with
`ROOT/bindings/v0.syl` or `ROOT/bindings/p0.syl` providing the corresponding
shared host cell. Use a compiler supporting the selected source syntax.
A generated root may contain a copy of common hardware. Conflicting
versions are an error. `--lab` locates the common CPU lab tree.

| Profile | Host | Register reads | Multiplier latency | Dispatch |
|---|---|---|---:|---|
| single | V0 | combinational | 1 | one |
| dual | V0 | synchronous | 3 | up to two |
| v11-single | V11 | combinational | 1 | one |
| v11-dual | V11, late ALU | synchronous | 3 | up to two |
| ooo | P0 | combinational | 3 | up to two |
| ooo-sync | P0 | synchronous | 3 | up to two |
| ooo-p | P, GEN_BITS=30 | synchronous | 3 | up to two |
| ooo-wrap | P, GEN_BITS=1 | combinational | 3 | up to two |

## Checks and evidence

* The compiler emits an RTL file list, interface and source map. Verilator
  compiles that RTL with the driver and assertions. Warnings remain in
  `build.log`. A 96-instruction image runs first. Native interactive simulation
  receives exactly the same drives, comparing every output before and after
  every rising edge except the pre-reset sample. Any unknown bit after reset
  fails. A synthetic X verifies this check. One- and two-word images exercise
  partial input pairs and drain.
* Workloads exercise immediate addition, addition, multiplication, packed
  byte addition, unsigned division and both private counters, plus subtraction
  on V0. The images include dependencies, register zero, signed boundaries,
  divide by zero and randomized operand/register choices. The driver varies
  freeze or divider advance, V0 writeback readiness and both CFU command
  and response inputs. Both lanes see a valid candidate while enough words
  remain, even in the single-dispatch configuration.
* The C++ interpreter reads the original image in order, independently of
  dispatch and completion. It checks PC, instruction, destination, register
  data, ordered dynamic tokens and P0 next PC. V0 has no next-PC tap, so its
  straight-line successor is inferred and the next observed PC is checked.
  Data for a discarded write to register zero has no architectural effect.
  V11 uses the actual next-PC pin, requires zero reservations at drain
  and rejects unexpected memory commands or redirects. Its memory bus
  is ready with no responses because this workload has no loads or stores.
  P also rejects memory traffic and traps in this arithmetic workload.
  Both CFU counts must agree at drain. P0 and P must report empty. The driver
  watches for extra retirements for 64 quiet cycles after the last record.
  The first and inter-retirement watchdogs allow 512 empty cycles. The first
  long tape also passes through the independent Python Machine. Repetitions
  must have identical hashes.
* Long runs leave waveform recording off. `stats.json` covers simulation,
  inline checking and tape writes, excluding compilation, image generation,
  process start, image loading and the offline Python pass. Peak RSS uses
  Linux VmHWM for the simulation process. `summary.json` includes raw rows,
  median and nearest-rank p95. Build time is reported separately in
  `configuration.json` along with source, RTL and harness digests.
* `flip` corrupts one observed write. `drop-tail` suppresses the final
  observed retirement. Both are monitor tests. The RTL pins remain intact.
  A mismatch records the first divergent field, cycle, token, order, remaining
  count and drain status in `first.json`. The driver automatically replays
  from reset with the captured inputs, checks that the first error repeats,
  and writes `replay/window.vcd` beginning up to 32 cycles before detection.
  For the tail timeout the window shows the final stall. The original last
  transfer is earlier. The two injected cases also replay through the Syl
  interactive protocol and compare the raw RTL window. Run `replay_test.py`
  on a failing directory for the same pin check or a successful one for an
  offline Python model check. Replaying millions of native cycles is slow.
* `mutation_test.py` modifies a temporary copy of the manual V0 binding
  so the multiplier returns its product plus one. A real RTL disagreement
  must prevent long-run measurements. Both Verilator and the native engine
  must reproduce the erroneous pin value. No observer fault is enabled.
* `trace_test.py` converts the short capture to `syl.cpu.events/1` using
  pre-edge acceptance and retirement and post-edge outputs. It checks
  against independent ISA frames, corrupts one register write, verifies
  prefix replay and records the observation port's Syl and RTL spans.
  These spans identify the observation point only.

## Tapes

`image.bin` contains little-endian 32-bit instruction words starting at
PC zero. `inputs.bin` has one byte per cycle starting at synchronous reset.
Bits 0 through 5 block advance, V0 writeback, command 0, response 0, command
1 and response 1 respectively. Bits 6 and 7 encode the number of accepted
words, used to reconstruct the next cycle's cursor. `retire.bin` contains
little-endian records of cycle delta (16 bits), hardware tag (32 bits)
and data (32 bits) in observed order. Delta zero between retirements means
two commits in one cycle. PC, word and destination are verified online and
derivable from the image on success. The short-generation P profile
checks the raw tag modulo eight at dispatch and retirement. The external
trace maps each live tag to its unique acceptance ordinal, preventing
confusion between successive generations of the same slot. The tapes are private files of this
harness. The interactive protocol is unchanged.

This suite measures straight-line arithmetic on the V0, V11, P0 and P interfaces.
Branch recovery, memory, privilege, Linux, board operation and different
production interfaces need their own tests. A short four-state comparison
does not establish absence of unknowns on every long-run cycle.

## Production measurements

Install and verify the selected package for each row above with the same
release compiler and common hardware tree. Set `SET` to a directory containing
one directory per profile (for example `$SET/v11-dual`). Each must contain
`instance.json`, the installed `src` tree and the native installation record
(`assembly.json`). Keep the package lock and the independent
installation verification log. The runner checks record hashes for installed
Syl files, compiler and instance before building. A missing profile fails
without falling back to manual bindings. The P host needs both `p0.syl`
and `extra.syl` under `src/bindings`. V11 delegates through both
`v11.syl` and `v0.syl` and uses `cores/inorder/reserved.syl`.

```sh
python3 -IB cpu-lab/tests/long/install_test.py --lab "$CPU_LAB" --sylc "$SYLC" --out "$OUT/install"
SET="$OUT/install/set"
python3 -IB cpu-lab/tests/long/run_test.py --lab "$CPU_LAB" --sylc "$SYLC" \
    --binding-set "$SET" --seed 2026 --runs 7 --count 1000000 --out "$OUT/cpu"
python3 -IB cpu-lab/tools/long/series.py "$OUT"/cpu/* --backend ecp5 --out "$OUT/physical"
```

Each measurement elaborates the common host top with the parameters above
and the verified package's bindings. Installed wrapper tops may expose extra
ports or fix other defaults. Verify those wrappers separately. The runner
records package digests and actual host parameters in `configuration.json`.
The `launch_checked_ns` interval includes simulation launch, retirement
checks, tape and source checks, and comparison with the first run for later
repetitions. The independent offline Python pass runs outside this interval.
Use `launch_cycles_per_second` and `launch_retired_per_second`
for the registered measurement. The shorter engine-only values remain
available for diagnosis.
