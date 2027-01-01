# Native SystemCore board

Build with `cargo build --release --locked -p syl-linux-board` from the repository root. Supply the matching CPU package root and the frozen images directory. Verify the W4 sources and all six input files first. For a historical V2 archive add `--rtl-profile v2` to the verifier as described in FRAME.md.

```sh
python3 cpu-lab/native-sim/verify_inputs.py "$CPU_LAB" "$IMAGES"
target/release/syl-linux-board "$CPU_LAB" true full "$IMAGES" out/first 65536 detail 0 1024
target/release/syl-linux-board "$CPU_LAB" false requests "$IMAGES" out/boot 150000000 hot
```

The boolean selects CACHE. The runner uses syl_session to resolve cores.privileged.system.SystemCore with EXT, F and D disabled. It specializes the HWIR with syl_sim and forces two-state JIT compilation. Any failure is fatal. State starts at zero with explicit design memory contents applied. The first four rising edges reset the core. External 64 MiB physical memory starts at 0x80000000, zero-filled except for firmware.bin, Image, board.dtb and rootfs.cpio at offsets 0, 2, 30 and 32 MiB respectively.

In `full`, the first settle produces all outputs. In `requests`, only five request ports need to be available until the final settle. An idle cycle preserves the response. Each active request receives the board response, then settles again and must remain stable. Only successful stores take effect, once per transaction. MMIO covers mtime, mtimecmp, UART and shutdown. The core handles instruction execution, address translation and traps. Both paths sample before the rising edge. The reported terminal PC includes the last edge, sampled outside hot timing.

Use a dedicated output directory per run. A cycle limit permits a successful prefix. Require `finished=true` and `shutdown=21845` for a normal shutdown. The summary includes actual engine, fallback, phase, JIT body bytes, first retirement per mode, counters, checksum and nanosecond timings. Both modes collect UART bytes in memory and write uart.bin after timing. Detail also streams SHA-256 chunks, trap records, selected V2 events and optional raw records in the supplied half-open cycle range. Compare matching modes and raw ranges. Only hot mode is suitable for timing.

- `SYL_BOARD_DEVICE=byte` uses a byte loop instead of direct little-endian RAM accesses.
- `SYL_BOARD_RESTART=1` in hot mode runs twice, restoring the initial JIT state and loading a fresh board. It verifies both runs agree and reports the second timing.
- `SYL_BOARD_PROFILE=1` adds intrusive per-stage clock reads. Response time includes reading the request and driving its reply. Device time includes stability checks and writes. Observation time includes all event checksums. Exclude these runs from speed comparisons.

## Optional JIT passes

Leave `SYL_BOARD_OPT` unset or empty for the unoptimized schedule. Supply a comma-separated subset of `sparse,bits,lazy,dedup,writeback` to select passes. Unknown, repeated or incompatible flags fail. The `bits` pass requires `sparse`. The summary records the list as `opt` and the actual request strategy as `request_plan`. In requests mode the usual strategy is `static`. With `sparse`, the `sparse-shared` strategy shares a single incremental schedule and cache across both settles, without a separate static request slice.

Profiling adds dynamic JIT operation counts in `arithmetic_counts` for multiply, high multiply, divide and remainder, in that order. These count executed FastOps during timed cycles, including both settles and edge work. The final PC sample is excluded. Disabled counters are zero.

The additional `reuse` flag requires requests mode without `sparse`. In this strategy the summary counts successful request cone reuse (`reuse_hits`) and invalidations requiring a full recomputation (`reuse_fallbacks`). Both are measured independently of profiling.

The `pending` flag requires requests mode with `sparse`. It selects separate request and full entries with shared partition state. In profiled runs, `pending_counts` contains total groups, request groups, indexed-read groups, request group executions, full group executions and full group executions already evaluated during the preceding request phase. These six fields are zero when profiling is disabled or the pending strategy is inactive.

## Experimental native C phases on 64-bit Linux

Build with `cargo build --release --locked -p syl-linux-board --features aot`.
An unset `SYL_BOARD_AOT_DIR` retains the JIT. Set it to a local, trusted private
directory created with `mkdir -m 700` to require `cpu-aot`. Use an empty
`SYL_BOARD_OPT` and disable profiling. Both full and requests schedules work.
A missing feature, bad directory, compiler error or invalid artifact fails the run.

The directory contains executable code. Only use a trusted compiler environment,
parent directories and cache contents. Create a fresh directory after host or
toolchain changes. The digest detects accidental damage. Each key includes C
source, GCC version, native target options and flags. The first run compiles
`model.c` with the command in `build.txt`, subsequent runs verify and load the
same `model.so`. This requires /usr/bin/gcc and /usr/bin/size. Capture stderr for
cache hits, paths, flags, object size and hashes. The summary reports .text bytes
as `code_bytes`, `aot_edges` alongside the existing edge count, `jit_ns=0` and
`aot_ns` including generation, compilation or cache verification, and loading.
`compile_ns` includes frontend and AOT work. The existing scored JIT harness
requires its original engine label. Keep AOT results separate.

To check both hardware cache settings including device feedback, restart,
cross-process reuse and rejected cache corruption, use a fresh output path.

```sh
python3 cpu-lab/native-sim/tests/test_aot.py target/release/syl-linux-board "$CPU_LAB" "$IMAGES" out-aot --blocks 16
```
