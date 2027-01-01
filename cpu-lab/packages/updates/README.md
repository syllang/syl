# Indexed value update

`use packages.updates.indexed.IndexedUpdate` imports a combinational cell.
`IndexedUpdate<N, A, W, POLICY>` takes an old array of N W-bit unsigned words
and two requests. Each has an enable, A-bit address, data word and W-bit write
mask. Bit 1 replaces the corresponding bit. Row zero is the least significant
word when packed. N and W must be positive and A must be at least
`max(1, clog2(N))`. A single request uses `en1 := 0`.

Each enabled, out-of-range request sets its own `oob` and has no effect on
any row. Two in-range requests to different addresses both apply. On the same
row the policy is chosen at elaboration.

| POLICY | Same-row action | conflict |
| --- | --- | --- |
| 0 | Keep the old row | 1 |
| 1 | Apply only port 0's mask, even if empty | 0 |
| 2 | Merge disjoint masks. If any bit overlaps, keep the entire old row | 1 on overlap |

A request with an empty mask still participates in arbitration. There is no
implicit retry, memory port, clock or bypass. The caller owns the array and
can bind the result to a single whole-array `next`. See
[`clocked_test.syl`](../../tests/updates/clocked_test.syl).

## Unknown inputs

Each port decodes its address with ordinary RTL `==` against each legal row.
Known mismatches cannot change the row. A possible match produces X, then the
priority multiplexers keep equal data bits across possible branches and
return X where they disagree. Unselected old bits preserve X and Z. Collision
checks are local to each row so a possible collision cannot disable unrelated
rows. The out-of-range indication is enable AND no decoded match. It can be X
even for a full address space with an unknown address. This deliberately
follows ordinary RTL operations without inferring correlations between X bits.

## Replay

Run from the repository root with Python 3.10+, `sylc`, `iverilog`, `vvp` and
`yosys` (including ABC) on PATH. Set SYLC to an absolute executable path to
override the compiler.

```sh
python3 -IB cpu-lab/tests/updates/update_test.py --scale
```

Omit `--scale` to run the one-, three- and five-row cases only. The script
checks invalid policy and address width at native simulation startup. Baseline
`sylc check` alone does not enforce these elaborated guards. It checks a
clocked consumer for one Yosys DFF bank and replays 1,024 edges with resets.
The combinational comparison runs Syl interactive simulation, generated SV
and a direct per-row SV specification. An independent Python model applies
binary requests by address. The 3×2 case crosses both enables, addresses and
masks exhaustively and tries every pair of four-state addresses with disjoint
and overlapping masks. Other inputs include seeded random words (0xD15A).
Yosys proves the combinational miter for binary inputs only. Four-state
equivalence is sampled.

## Selection and cost

Keep the combinational library for small tables with two writers. It shares
address decoding and centralizes the mask and collision rules. The cost scales
with the number of rows times word width. For a latency-critical path, compare
the selected policy after target mapping. There is no evidence here for
changing the language's assignment rules or relaxing memory-write checks.

Measured with Syl 0296e999 and Yosys 0.69+59 d85872386,
`synth -flatten -lut 6` and `ltp -noff`. Entries give LUT count / longest
logic path in levels, with identical inputs and outputs. Both designs are
combinational. These figures exclude storage and physical routing.

| Rows × bits | Policy | Direct rows | IndexedUpdate |
| --- | --- | --- | --- |
| 8 × 32 | 0 | 540/3 | 540/3 |
| 8 × 32 | 1 | 717/2 | 528/3 |
| 8 × 32 | 2 | 815/4 | 815/4 |
| 16 × 32 | 0 | 1077/4 | 1077/4 |
| 16 × 32 | 1 | 1296/2 | 1056/3 |
| 16 × 32 | 2 | 1097/5 | 1097/5 |
| 32 × 32 | 0 | 2157/4 | 2157/4 |
| 32 × 32 | 1 | 2112/3 | 2114/3 |
| 32 × 32 | 2 | 2183/5 | 2183/5 |
| 64 × 32 | 0 | 4357/5 | 4357/5 |
| 64 × 32 | 1 | 4200/3 | 4196/3 |
| 64 × 32 | 2 | 4375/6 | 4375/6 |

The two rejection-capable policies matched the reference at all four sizes.
Priority used fewer LUTs at 8 and 16 rows with one extra logic level. At
32 and 64 rows the priority implementations differed by at most four LUTs
and had equal depth.
