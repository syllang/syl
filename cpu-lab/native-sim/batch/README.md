# T11 independent trajectories

Schedule after L4 and S0. Select the final workload and reserve the hardware before running. The included synthetic register-and-guard circuit qualifies the harness. Source and mutant are archived with SHA-256 in every run. Report T11 separately from Linux boot and single-trajectory timing.

Apply the example manifest hunk in the integration checkout and build in a fresh target directory. The output and cache paths below must belong to the assigned run.

```sh
git apply cpu-lab/native-sim/batch/cargo-example.patch
CARGO_TARGET_DIR="$RUN/target" cargo build --locked --release -p syl-linux-board --example syl-batch-study
CARGO_TARGET_DIR="$RUN/target" cargo test --locked -p syl-linux-board --example syl-batch-study
SYL_BATCH_STUDY="$RUN/target/release/examples/syl-batch-study" \
  python3 cpu-lab/native-sim/batch/tests/test_batch_study.py
taskset -c "$N" "$RUN/target/release/examples/syl-batch-study" "$RUN/cpu" cpu
SYL_CUDA_CACHE_DIR="$RUN/probe-cache" taskset -c "$N" \
  "$RUN/target/release/examples/syl-batch-study" "$RUN/cuda" cuda
```

The example accepts `OUT cpu|cuda|both [CYCLES [SEED [LARGE_BATCH]]]`. Default runs use 96 edges, seed 20261231 and batches of 1, 16, 256 and 512. The CPU tests also exercise size 257, crossing both the 256-lane boundary and the 64-lane CPU tile boundary. The manifest records all replay coordinates. Capture the integration SHA, executable hash, compiler and driver versions and actual host/core/device assignment alongside the output. Use fresh output paths for any repeats. Set `SYL_BATCH_TEST_CUDA=required` to add the device acceptance test and reject missing hardware, or `SYL_BATCH_TEST_CUDA=optional` to test honest refusal on a machine without CUDA.

## Stimulus and differential

Lane IDs start at zero and retain their input stream across batch sizes and CPU tile assignments. Clock edges start at one. The first edge resets the register. All engines receive the low 48 bits of the existing stateless `batch_stimulus_word(seed, lane, edge, 2, 0)`. CUDA computes that word on device from the seed and coordinates. The CPU run materializes the entire stream once per cohort and uses the same values for each engine. The fixture contract verifies that the physical data port occupies word index 2.

The control case exposes the registered payload and a zero marker. The mutant adds a marker predicate over four chosen payloads. They correspond to lane 0 and the last lane of each larger cohort, at distinct scheduled edges. Each lane runs an independent trajectory. The detector checks each marker against the lane and edge schedule, including later edges after the first mutation. It rejects missing, extra, or early events even if both engines agree. The lane record includes the first raw mutation, the first schedule mismatch, and the first reference mismatch. Scalar two-state reference is checked against the fixture's register rule. The other engines are checked against the scalar trace, including both raw output words, at every edge. The marker is a differential fault oracle. The fixture has no language-level assertion.

CPU hot passes repeat with fresh state and verify every final word against the detailed pass. CUDA bulk launches verify the standard runner digest against exact detailed outputs. Result mismatches, probe/tool errors, and unavailable hardware are separate. Exit 0 means the requested evidence passed, 77 reports a missing CUDA toolchain or usable device, and 1 signals an error. In `both` mode with unavailable CUDA, CPU evidence is still collected and the overall exit remains 77.

## Time and data boundaries

- `source` and `compile` report source-to-design, CPU FastProgram construction, CUDA generation and CUDA executable compilation separately. CPU model allocation and stimulus materialization have separate fields.
- CPU `hot` wall includes precomputed input copying, simulator advancement, final output collection and measurement overhead. `input_ns`, `step_ns` and `output_ns` delimit these operations. CPU throughput uses hot wall time. CPU traversal uses one host thread for each engine. Timed detail observations are excluded from throughput.
- CUDA bulk metrics report runner wall, CUDA kernel events, H2D, D2H, and reduction independently. H2D is the 16-byte summary initialization. Stimulus is device generated, so this experiment does not measure importing arbitrary host stimuli. Detail includes copied samples, and its transfer cost is separate. `executable_reused` indicates reuse of this harness's previously built runner. The `cuda_cache` rows separately exercise Syl's native content cache with a fresh directory per cohort and variant, an actual miss followed by an actual hit, and a digest check on both. Probe and launcher work remain in the cache-pair wall time.
- The throughput rows group comparisons by `comparison_scope`. Compare CPU engines within `host_cpu` and CUDA runs within `device_cuda`. The CPU hot path drives precomputed host inputs, advances the simulator through its per-edge settle path and collects final host words. The CUDA bulk path generates stimulus in the kernel, uses its bulk settle schedule and reduces final words on the device. The wall and kernel fields describe these workloads separately. A ratio across the two scopes mixes stimulus generation, settle work, collection and host/device launch costs.
- A lane's first failure edge is its first raw difference versus the control. `sample_available_ns` measures from the start of the timed detail pass to host capture of that edge's sample. CPU timestamps samples in its traversal order. The generated CUDA runner buffers trace output until process exit, so CUDA capture times share an end-of-process boundary. `detected_ns` includes the deferred differential scan. The first observed failure is the minimum available or detected wall time among affected lanes, and the slowest is the maximum. Both wall-time ranges are independent of the earliest and latest simulated edges. Throughput passes do not contain per-edge observations.

The present synthetic scope has no board workload, Linux images, or Verilator performance comparison. Run the independently accepted S4 workload before generalizing beyond this fixture.
