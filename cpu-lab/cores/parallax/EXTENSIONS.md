# Install a two-read, one-write operation

The `Parallax` host has one downstream arithmetic slot. It accepts a pure
32-bit combinational Syl operation. The installer adds a tagged pipeline
and connects decode, rename, issue, forwarding, writeback and recovery.
Python 3.11+ and `sylc` on PATH are required. The tests use Icarus Verilog.
Run from the repository root.

## Downstream package

Copy `cpu-lab/tests/parallax/package` to a new directory you own. Edit only
your package and tests. The supplied `profile_test.toml` is a complete example.

```toml
lq = 4
sq = 4

[operation]
opcode = 0xfc020000
latency = 3
source = "operation_test.syl"
cell = "SumInverted"
```

```syl
cell SumInverted(lhs: in UInt<32>, rhs: in UInt<32>, value: out UInt<32>) {
    value := lhs + (not rhs)
}
```

Choose a 32-bit hexadecimal base word with bit 31 set and bits 14..0
clear. Those low bits encode rk, rj and rd, five bits each. Use
`opcode | rk << 10 | rj << 5 | rd`. The operand order is lhs = rj,
rhs = rk. Register zero always reads zero and suppresses its own write.
The low half of opcode space is reserved for the host. A second operation,
side effects, clocks inside the user cell and variable-latency requests
are outside this API. Use a standalone Syl file within your package.

The pipeline has 1 through 16 advancing edges. The single latency in
the package controls both result and token transport. A concurrent multiply
response has priority and holds a resident extension response. Dependencies
wait for the actual completion event. An eligible new operation may use
the same-edge forwarded value. The LSU and integer writeback arbitrate
behind the long arithmetic path. A wrong-path request is speculative.
Recovery clears outstanding extension stages. A stale token trips the
host assertion and cannot update the PRF or wake dependent operations.

```sh
python3 -IB cpu-lab/cores/parallax/install.py my-package/profile_test.toml --work /tmp/p2-out
iverilog -g2012 -s core_test -o /tmp/p2-out/sim /tmp/p2-out/core.sv cpu-lab/tests/parallax/core_test.sv
```

Use a new build directory each time. Put the program in `image.hex`, one
eight-digit word per line, starting at byte address 80000000. End with
06488000 (IDLE). The example below assumes ten words. A positive `goal`
limits the number of reported retirements on a looping program.

```sh
(cd /tmp/p2-out && vvp sim +words=10 +seed=37 +goal=-1 +inject=0 +events)
```

`ISSUE` contains cycle, token, PC, instruction, physical source numbers,
and both operand values. `WB` contains cycle, token, physical destination,
data and extension forwarding enable. `COMMIT` contains cycle, PC, word,
architectural destination, data, next PC and fault. Correlate issue and
writeback by the full token. Recovery appears as `FLUSH`. Uninstalled
opcodes retire with fault 1. Remove the entire `[operation]` section to
uninstall. Set `lq` in 1..32 and `sq` in 1..16 for independent capacity
changes. Defaults are 8 and 8. These are compile-time dimensions.

The installer writes `core.sv`, `source-map.json`, `sources.json` and a
standalone Syl source tree. Compiler diagnostics name the staged module.
`sources.json` points from it to the package or configuration file. Keep
the generated directory read-only. Rebuild from the package for each change.
For a test that checks dependency timing, bypass, link recovery, uninstall,
opcode conflict, latency range and a missing implementation, run

```sh
python3 -IB cpu-lab/tests/parallax/install_test.py --work /tmp/p2-install-check
```

## Using the B assembler

A built `syl-assembly` with host P support can supply the same arithmetic
slot. Use the assembly profile to declare the operation and choose its
implementation. See `cpu-lab/profiles/b/README.md` for package syntax.
A queue-only TOML may accompany `--assembly`. Declaring the operation
twice is an error.

```sh
(cd cpu-lab && syl-assembly build profiles/b/p.profile /tmp/p2-binding)
python3 -IB cpu-lab/cores/parallax/install.py --assembly /tmp/p2-binding --work /tmp/p2-assembled
python3 -IB cpu-lab/tests/parallax/install_test.py --assembly /tmp/p2-binding --work /tmp/p2-b-check
```

The adapter reads the P plan's `alu` slot and stages the selected map
and `bindings/extra.syl`. The generated `p_two_read` and `p_execute`
supply the only decode and operation definitions. A zero-delay map
gets one result register. This adapter imports just that slot. The
host keeps its six-stage multiplier, memory, branch and integer paths.
The assembly test targets the supplied XOR profile. Use a package-specific
oracle for other operations.

## Using a native C assembly binding

Use the compiler with native assembly support and the task 12 base selector
and FX package. Point `SYLC` at the compiler's absolute path. As with B, a
queue-only TOML may be supplied. The installer puts the extra map into
`bindings/extra.syl`, imports the original `PDecode` assembly for recognition
and uses `p_execute` for the operation. The registered result takes one
advancing edge. P2 restricts the slot to words with bit 31 set. Repeat
`--dependency package/module.syl` for additional modules relative to
`cpu-lab`. The dependencies and adapter are recorded in `sources.json`.

```sh
python3 -IB cpu-lab/cores/parallax/install.py --native cpu-lab/profiles/c/bindings/extra.syl --work /tmp/p2-native
python3 -IB cpu-lab/tests/parallax/install_test.py --native cpu-lab/profiles/c/bindings/extra.syl --work /tmp/p2-native-check
```

The native sample test also mutates the operation into a conflict with
ADD4. The installed compiler must reject the overlap. The common
`tag_test.sv` forces a canceled response while its old ID is still
physically present in an empty ROB slot. It runs with simulation assertions
disabled and checks writeback, forwarding and wakeup directly.
