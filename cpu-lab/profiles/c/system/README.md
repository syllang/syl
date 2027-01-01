# P with a downstream two-source operation

Use a native compiler that supports the four-argument `@partition` across
imported selectors. From the repository root, set `SYLC` to the absolute
path of this compiler and put Icarus and vvp on PATH. Each test creates a
new directory and uses the installed execution and memory ports.

```sh
work=$(mktemp -d)
python3 -IB cpu-lab/tests/native/system_test.py --out "$work/classify"
python3 -IB cpu-lab/tests/native/system_test.py --out "$work/recovery" --recovery
python3 -IB cpu-lab/tests/ooo/extension_test.py --root cpu-lab/profiles/c --out "$work/extension"
```

The additional operation in `../bindings/extra.syl` consumes two registers
and uses the ALU writeback slot. Its predicate also enters the partition
checked against the actual P0 selector and the LA32R base reservation.
Both the bare P project and the `PInstalled` root import this module.

`PInstalled` forwards the P interface and adds two three-bit operation
outputs. Sample `operation0` or `operation1` only when the corresponding
commit is valid. Codes 0 to 5 have the existing `p_extension` meaning and
6 is the downstream XOR. The probe classifies the retired word and never
feeds issue or wakeup. Its extra hardware should be counted separately
when comparing area with a bare P core.

The first test rejects collisions with ADD4 and the base integer map,
checks retirement identity and destination values against the LA32R model,
and compares pre- and post-edge samples with the emitted RTL. The second
test uses a tiny generation field, delayed responses, killed reads, MMIO
and a stalled command during local reset. The third runs the shared P
extension workload directly against the underlying CPU.

## C-only system SDK

Use an installed SDK built with `--only C --system` for V11 and P. Set
`SDK` to its absolute installation directory. The commands below create an
editable project and keep generated output outside the source tree.

```sh
work=$(mktemp -d)
export CPU_LAB="$work/lab" SYLC="$SDK/bin/sylc-c"
python3 -IB "$SDK/install.py" init C "$CPU_LAB"
installer="$CPU_LAB/profiles/c/install.py"
for host in V11 P; do
  python3 -IB "$installer" --profile "$host" --out "$work/$host"
  python3 -IB "$installer" --profile "$host" --out "$work/$host-second" \
    --param CFU0=false --param ADD0=false
  python3 -IB "$installer" --profile "$host" --out "$work/$host-removed" \
    --param CFU0=false --param CFU1=false --param ADD0=false --param ADD1=false
  python3 -IB "$installer" --profile "$host" --out "$work/$host-replay" \
    --verify "$work/$host/assembly.json"
done
python3 -IB "$CPU_LAB/tests/native/products_test.py" --lab "$CPU_LAB" --out "$work/transactions"
python3 -IB "$CPU_LAB/tests/native/system_test.py" --lab "$CPU_LAB" --out "$work/retirement"
python3 -IB "$CPU_LAB/tests/native/system_test.py" --lab "$CPU_LAB" --out "$work/faults" --recovery
```

Both RV hosts use the selectors in `bindings/v0.syl`. The V0 host checks
the installed operations against ADDI, ADD and SUB. V11 adds a read-only
`bindings/v11.syl` adapter. It checks both lanes against the same
`cores/inorder/reserved.syl` maps used for BEQ, BNE, LB, LH, LW, LBU,
LHU, SB, SH and SW in the host. A downstream change still uses
`--binding path/to/v0.syl` for either host. In the V11 instance inspect
`V11Units_0.units` for the execution units formerly under `V0Units_0`.
Both new files participate in the source lock. Regenerate instances and
probes when switching to this hierarchy.

The test changes the ADD4 predicate on each lane to collide with every
reserved V11 encoding. It also installs the secondary LW encoding as a
byte-wise add on V0, where LW is available for custom use. A separate
V11 secondary-only installation uses opcode 0x2b. Both exercises check
retirement, removal of the old encoding and replay of the changed binding.
`REQUIRE_ADD4=true` additionally requires
an enabled route in V11. An absent CFU raises an illegal instruction trap
there. P keeps its input ready low for that instruction.

The installation test checks the count of actual `CountCfu` instances
with both devices installed, only device 1 installed and both removed.
With both installed it issues a sequence of commands to alternating devices
and resets just device 0. Commands are serialized. READY remains high while
a reply is outstanding. The test tracks the pre-edge command, transfer and
retirement token and checks each private counter after every edge. It
compares native simulation to Icarus, including two broken implementations
built in fresh packages. One allows repeated transfers before a response.
The other increments on an offer even while blocked. The recorded samples
and installed source for each case stay in its own output directory.

## C-only product SDK

Include `--products` in the SDK build for these entry points. Use the same
initialized project and tool paths. The Parallax driver also locates
`sylc` by name. For the host regression scripts, install Icarus, Python
Unicorn and a Clang toolchain with RISC-V and LLD.

```sh
mkdir "$work/bin"
ln -s "$SYLC" "$work/bin/sylc"
export PATH="$work/bin:$PATH"
python3 -IB "$CPU_LAB/cores/parallax/install.py" --work "$work/p2" \
  --native "$CPU_LAB/profiles/c/bindings/extra.syl"
python3 -IB "$CPU_LAB/cores/riscv/install.py" --lab "$CPU_LAB" \
  --bindings "$CPU_LAB/bindings" --out "$work/v1"
python3 -IB "$CPU_LAB/cores/privileged/install_policy.py" --lab "$CPU_LAB" --out "$work/v2"
python3 -IB "$CPU_LAB/cores/privileged/install_policy.py" --lab "$CPU_LAB" --disabled --out "$work/plain"
python3 -IB "$CPU_LAB/tests/parallax/install_test.py" --work "$work/parallax" \
  --native "$CPU_LAB/profiles/c/bindings/extra.syl"
LAB="$SDK/cpu-lab" python3 -B "$CPU_LAB/tests/riscv/test_extension.py"
CPU_LAB="$SDK/cpu-lab" python3 -B "$SDK/cpu-lab/tests/privileged/test_install.py"
```

* P2 (Parallax) consumes the two-read predicate and execution map from
  `extra.syl` via its own installer. The native XOR uses latency one.
  The other tested latencies belong to the Parallax operation package.
  P2 exposes no pair of CountCfu command ports.
* V1 packages predictor, instruction source and execution extension choices
  from the editable `bindings` directory. The installer stages source.
  Its extension test compiles and executes an external XOR on either lane
  and checks removal on RV32 and RV64.
* V2 compiles `extensions/policy.syl` through the supplied `InstalledCore`
  template. The disabled build selects SystemCore directly. The installation
  test checks effects and faults with and without the policy.

V1 and V2 use ordinary Syl interfaces compiled by the supplied compiler.
Their host tests build isolated projects with their own sample inputs.
The V11/P assembly record, encoding checks and CFU guarantees do not
extend to these two host-specific installation mechanisms.
