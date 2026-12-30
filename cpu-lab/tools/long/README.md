# Physical measurements for the long tests

Use Linux with procfs and Yosys. Choose either a licensed Vivado 2019.2
environment or nextpnr-ecp5. Both jobs are out of context. Neither invokes
a programmer, generates a bitstream or sets board pin assignments.

Start with a completed [long-test profile](../../tests/long/README.md).
The flow checks source and RTL hashes against the captured build. It runs
on the exact file list with the named host as top, with no scan wrapper.
Keep the input directory unchanged and use fresh output directories.

```sh
python3 -IB cpu-lab/tests/long/route_test.py -v
python3 -IB cpu-lab/tools/long/route.py /tmp/retire/ooo --backend vivado --out /tmp/p0-xc7
python3 -IB cpu-lab/tools/long/series.py /tmp/retire/v11-dual /tmp/retire/ooo-p \
    --backend ecp5 --out /tmp/ecp5-pilot --calibrate
```

For measured runs reserve a quiet machine and drop `--calibrate` for seven
serial rounds rotating the starting profile. Each profile must have its
own distinct name and seven verified million-retirement runs at seed 2026.
For production pass all eight directories from the verified binding set.
Keep backend,
device, tool versions, constraints, stimuli seed and the measurement
boundary fixed. Compare architectures within their own workload. The
two ISA images exercise similar operations, with different encodings.
The runner records raw measurements in samples.jsonl, grouped p50 and
nearest-rank p95 in summary.json. Wall time spans the entire job. Peak
RSS is Linux wait4's high-water mark, not simultaneous aggregate usage.
ECP5 reports independent Yosys synthesis and nextpnr place-and-route times
as well as the complete process wall time including checked extraction.
Timing misses stay in the raw results, increment the failure count and
block acceptance. Successful percentiles exclude them.
The preprocessor and implementation processes have a 16,000,000 KiB
address-space limit. The runner stops below 8 GiB system memory available.

* Vivado targets xc7a200tfbg676-2, two threads, 6.667 ns ideal clock.
  Other ports use zero external delay. Yosys first normalizes generated
  SystemVerilog to Verilog. Vivado synthesizes, optimizes, places and routes.
  Inspect checks.rpt, drc.rpt, timing.rpt, route.rpt and critical.txt.
  The measured resources are slice LUTs, flip-flops, block RAM tiles and DSPs.
  A setup or hold miss returns 2 after writing results.
* ECP5 uses the W2 portable settings. LFE5U-85F, CABGA756, speed grade
  8, seed 2026, one nextpnr thread and a 40 ns clock. Yosys synth_ecp5
  maps directly. nextpnr routes with global promotion and IO insertion
  disabled. Its report lists TRELLIS_COMB, TRELLIS_FF, DP16KD and
  MULT18X18D sites. The first includes arithmetic cells, so it is not a
  pure LUT count. Negative setup slack still returns 2, even though
  nextpnr is asked to keep the report. Hold closure is unverified.

Setup-limited MHz is 1000 divided by target period minus worst setup
slack in ns. Multiplying that estimate by the observed retired/cycle
ratio gives a workload-specific MIPS estimate. It does not establish
board frequency or application throughput. Inspect the actual slacks
and all warnings, including unconstrained paths. Neither flow measures
power or provides hardware evidence.
