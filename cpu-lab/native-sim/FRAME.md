# SystemCore Linux comparison protocol v1

V2 ran Verilator. The historical `test_boot.py --syl` accepted an arbitrary
executable. The V2 rebuild script passed `rtl/obj_dir/VSystemCore`, built with
`verilator -O3 -CFLAGS "-O3 -march=native"` from generated SystemVerilog and
`tests/linux/test_system.cpp`. Check the command in `run-*/status.json`, its
recorded executable SHA-256 and `obj_dir/VSystemCore__verFiles.dat`. The old
`target` field alone cannot identify an engine.

## Frozen inputs and reference

Use V2's existing archive and images or restore them from a repository
containing the revisions in `restore_v2.sh` with the original LLVM toolchain
and kernel build prerequisites. That script requires a local Linux 6.6.30
tarball, checked by the pinned build script. It creates a fresh directory.
The six image hashes include the kernel configuration and init binary.
The default `rtl.sha256` pins the W4 SystemCore import closure in this
checkout. All reachable files must be listed, including imports for disabled
extensions. For a deliberate update, follow each simple `use module.symbol`
from `cores/privileged/system.syl` recursively to `module.syl`, replacing
dots in the module name with slashes. Sort the unique paths relative to
`cpu-lab` and record SHA-256, two spaces, path and newline for each.
Review both new imports and removed paths. Keep `rtl-v2.sha256` unchanged.
It pins the historical package, including six files outside its import graph.

Use the same clean revision for the CPU sources, SYLC, board and runners.
For V2 reproduction, set `lab=$V2/archive/cpu-lab` and `profile=v2` instead
of the W4 assignments below. Both inputs use the same frozen images.
`--rtl-profile` selects the source lock. The positional build variant
`v2` selects compiler flags independently. Check `rtl_profile` and the full
`rtl` mapping in the model manifest before comparing runs.

## Reproduce a W4 boot

Run from this directory in a clean checkout with Verilator, GNU Make, a
C++17 compiler, Python 3.10+, GNU nm and OpenSSL development libraries on
a little-endian Linux host. Set `IMAGES` to the absolute path of the six
verified images (for example `$V2/work`). If needed, first run
`bash restore_v2.sh "$REPO" "$KERNEL_TARBALL" "$V2"`.
Set `OUT` to a new absolute directory outside the checkout without spaces.
Use default Cargo features and an unstripped release build.

```bash
set -euo pipefail
test -z "$(git status --porcelain)"
mkdir "${OUT:?}"
git rev-parse HEAD > "$OUT/revision"
lab=$(cd .. && pwd)
profile=w4
python3 -B verify_inputs.py "$lab" "${IMAGES:?}" --rtl-profile "$profile"
export CARGO_TARGET_DIR="$OUT/target"
cargo build --release --locked -p sylc -p syl-linux-board
export SYLC="$CARGO_TARGET_DIR/release/sylc"
board="$CARGO_TARGET_DIR/release/syl-linux-board"
sha256sum "$SYLC" "$board" > "$OUT/tools.sha256"
for cache in true false; do
    bash build_verilator.sh "$lab" "$OUT/build-$cache" "$cache" v2 --rtl-profile "$profile"
done
env -i HOME="$HOME" PATH="$PATH" python3 -B test_replay.py "$lab" "$IMAGES" "$board" \
    "$OUT/build-true/rtl/obj_dir/VSystemCore" "$OUT/build-false/rtl/obj_dir/VSystemCore" \
    "$OUT/boot" --phase full --rtl-profile "$profile"
sha256sum -c "$OUT/tools.sha256"
test "$(cat "$OUT/revision")" = "$(git rev-parse HEAD)"
test -z "$(git status --porcelain)"
```

The verifier and builder default to W4. The replay and acceptance commands
retain the V2 default for existing scripts. Always pass the profile when
using both. W4 replay checks each generated model against its build manifest,
the selected sources, the runner and the `sylc` next to the board. It runs
both CACHE settings with Verilator and the default native JIT, checks the
ordered cycle-block digests, events, traps, UART and terminal state, and
writes `boot/{true,false}/accept.json`. To recheck saved outputs without
running a model, repeat this command with each cache setting.

```bash
cache=true
python3 -B test_accept.py check "$IMAGES" "$cache" "$OUT/boot/$cache/verilator" \
    "$OUT/boot/$cache/native" --rtl-profile w4
```

The model sets CACHE as requested and disables EXT, F and D. All builds use
one execution thread, zero initialization, assertions enabled and no tracing.
`SIM_BUILD_JOBS` sets build parallelism only. `v2` keeps the historical
optimization flags and the installed Makefile's OPT_FAST. It uses the same new
instrumented runner as the other builds. `os`, `o3` and `lto` explicitly set
OPT_FAST to -Os, -O3 and -O3 -flto respectively. The os build also sets
-CFLAGS to -Os. In the V2 toolchain Verilator 5.053 prepends OPT_FAST to
the generated model's compiler arguments but appends it for the runner.
This makes v2 effectively -O3 for generated code and -Os for the runner.
Inspect manifest.optimization_flags per translation unit before comparing
variants. Treat identical effective builds as a single candidate. Check actual flag order in
`build.log` and tool versions, hashes and effective OPT_FAST in `manifest.json`.
With GCC, `pgo` requires an independent workload in `SIM_TRAIN_IMAGES`.
The generator must shut down cleanly before `SIM_TRAIN_LIMIT` (default
150000000). The build time includes training and both compilation passes.
Keep the training workload separate from evaluation and holdout inputs.
Accept a candidate only after comparing full detailed runs for each cache.

## Board and timing

Both tools take the trailing arguments
`IMAGES OUT LIMIT detail|hot [RAW_START RAW_END]`. See BOARD.md for native
arguments. LIMIT is a positive edge count. A prefix reaching LIMIT exits
successfully with finished=false. Acceptance additionally requires a successful
shutdown. Start with zeroed 64 MiB DRAM at 0x80000000. Load firmware.bin,
Image, board.dtb and rootfs.cpio at 0x80000000, 0x80200000, 0x81e00000 and
0x82000000 respectively. Boot at the base address.

Cycle numbers start at zero. Keep ready high, retry low, response and error
initially zero and held between transactions. Assert synchronous reset for
cycles 0 through 3. Drive ticks=floor(cycle/10) at 100 MHz CPU frequency
and irq=128 when ticks reaches compare (initially all ones), otherwise zero.
After reset, respond to a valid request and settle again. Check validity,
address, size, direction and store data for stability. Commit each successful
store once. Bad alignment and unmapped accesses return an error. The
eight-byte timer compare at 0x2004000 returns the old value even on writes.
Ticks is readable at 0x200bff8. UART status at 0x10000005 reads 0x60.
UART writes at 0x10000000 append one byte. A four-byte store at 0x100000
ends execution after the rising edge, with 0x5555 denoting success.

Sample retire and trap after response settlement, before the rising edge.
Record final PC after the last edge with inputs unchanged. hot_ns spans the
first reset cycle through that last edge, excluding model construction, image
load, finalization and file export. first_ns ends after the first rising edge.
For a same-process restart set SYL_BOARD_RESTART=1 in hot mode. Both runs
start from reset with fresh board state. warmup_ns records the first run.

## Trace and replay

Serialize unsigned little-endian 64-bit words, no padding. Within a cycle,
emit these records in table order. The timer record includes reset cycles.
All other records require their respective valid signal outside reset.

| Trigger | Words |
|---|---|
| Cycle zero or ticks or IRQ changed | cycle, 4, ticks, irq |
| Bus | cycle, 1, address, bytes, store, store data or zero, driven read data, error |
| Retire | cycle, 2, pc, mode, insn, rd, data |
| Trap | cycle, 3, pc, mode, reason, target, badaddr, satp, status |

Both modes store uart.bin and summary.json. The rolling checksum starts at zero.
For each word rotate left 7 bits then XOR the word. Multiply once per completed
record by 0x9e3779b97f4a7c15 modulo 2^64. This lightweight hot check supplements
the detailed SHA-256 comparison.

Detailed runs save chunks.txt with one line per 65536 cycles including empty
blocks and the final partial block. Each line contains decimal start, exclusive
end and lowercase SHA-256 of the block's serialized records separated by spaces.
events.bin holds the V2 subset in original order (MMIO or errored bus, first
retire per mode plus each millionth retirement, all traps). traps.bin holds
only traps. raw.bin holds records in the requested half-open range.

Run `python3 compare.py LEFT_OUT RIGHT_OUT` with matching modes. On a chunk
mismatch append the two numbers in differences.replay to each detailed
command and rerun from reset in new output directories. Compare again for
the first differing raw cycle, field and values. Preserve both raw files.
Prefix equality alone does not establish Linux boot. The historical
`measure.py` remains specific to the V2 archive. Its acceptance records
cannot establish W4 provenance.

## Build provenance

The manifest's `command_ns` entries correspond one-to-one with `commands`.
Each is a monotonic nanosecond interval around that subprocess. They exclude
other work such as compiler version queries. Measure continuous end-to-end
latency separately.

Only PGO retains `instrumented-VSystemCore` in the build root. Verify its
hash against `training.executable_sha256` and the final executable against
`executable_sha256`. Check the training command, all four image hashes,
completion, collected profile hashes and profile-use flags. Use independent
training inputs and a new build directory for each cache setting.
