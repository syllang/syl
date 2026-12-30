# KillableMulLo

Place `packages.mul.killable_mul_lo.KillableMulLo<32, LATENCY>` from a project rooted at `cpu-lab`. RV32 MUL and LA32R MUL.W both use the product modulo 2³². The host supplies operands and a 32-bit identity, including generation bits if it reuses slots. The host must keep live tokens unique.

`LATENCY` is the sole placement-time latency parameter. Supported values are 1, 3 and 6. With no stalls, a request sampled at rising edge n can first transfer its response at rising edge n + LATENCY. The datapath computes the low product at admission and delays the result with its token and valid bit. The six-edge setting measures the Syl implementation’s external timing.

| Event | Behavior |
| --- | --- |
| Request | Sample `req_lhs`, `req_rhs` and `req_token` when `req_valid && req_ready`. |
| Response | Consume `rsp_value` and `rsp_token` when `rsp_valid && rsp_ready`. |
| Output blocked | Hold the response and pause the pipeline. |
| `stall` | Pause admission and internal advancement. A valid response can still transfer. |
| `kill_valid` | Discard every matching resident `kill_token` even while stalled. Block a matching input for that edge. A killed output cannot transfer. |
| `flush` or `rst` | Suppress both handshakes and clear all validity on the edge. Reset is synchronous and active high. |

The pipeline can receive one request per advancing edge. A response transfer can coincide with admission. The output payload is observable only while `rsp_valid` is high.

Run the standalone check from the repository root with `sylc`, `iverilog`, and `vvp` on PATH.

```sh
python3 cpu-lab/tests/mul/mul_test.py --out /tmp/syl-mul-test
```

The test prints the exact source digest and seed. It uses a logical-time transaction oracle to compare pre-edge and post-edge observations from native Syl and emitted SystemVerilog at all three settings. It writes replay vectors, separate logs and waveforms, and verifies rejection of out-of-contract parameters and a timing mismatch of one edge in each direction.
