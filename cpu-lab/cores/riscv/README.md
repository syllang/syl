# V1 integer core

Compile from the repository root with a concrete top. The package root includes
`cores/inorder/{prefix,hazard}.syl`, `extensions/fx.syl` and
`packages/mul/killable_mul_lo.syl`, shared with the in-order host.

```sh
sylc emit --package-root cpu-lab cpu-lab/cores/riscv/v1.syl --top V1 \
  --param X=64 --param M=true --param C=true --out /tmp/v1.sv
SYLC=sylc python3 -B cpu-lab/tests/riscv/test_v1.py --full
SYLC=sylc python3 -B cpu-lab/tests/riscv/test_faults.py
SYLC=sylc python3 -B cpu-lab/tests/riscv/test_queue.py --full
SYLC=sylc python3 -B cpu-lab/tests/riscv/test_native.py
```

Use Python 3 with unicorn 2.1.4, Clang with RISC-V targets, LLD, Icarus and
vvp. Both full matrices also require Yosys with SAT support for the
integer binding check below. Use the matrix scripts' output directory
option to preserve source, images, oracle states and raw traces.
Default seed 20261230 drives both instruction generation and ready stalls.
The quick run uses eight profiles. Full mode crosses XLEN, M, C, CACHE,
PREDICT and DUAL (64 configurations), coupling ADD4 to C for this sweep.
It compares PC, original encoding, all 32 architectural registers after
each retire, store address/size/bytes and terminal breakpoint. The reference
steps Unicorn and implements the custom ADD4 separately. Directed tests
cover illegal encodings, disabled extensions, faults, redirection, same-pair
hazards and self-modification with FENCE.I.

| Parameter | Contract |
|---|---|
| X | 32 or 64. Base integer ISA including FENCE and Zifencei. |
| M | All multiply/divide variants, including RV64 W forms. Combinational except queued MUL. |
| C | Expand compressed encodings. Without C, IALIGN is four bytes. |
| ADD4 | Enable `extensions.fx` custom-0 packed byte addition. RV64 uses low 32 bits and clears upper bits. |
| DUAL | Shared Prefix grants a second simple integer operation on an independent pair. Two compressed instructions in a word or two aligned 32-bit instructions with a cached neighbor can pair. With neither CACHE nor C, fetch supplies only one instruction. |
| CACHE | Direct mapped, 16 aligned 32-bit words. Use only for a flat executable address space. Disable with external translation or protection checks. |
| PREDICT | Last-taken tagged target table. The guess selects an early cache lookup. Mispredictions refetch at the resolved PC, speculative addresses never reach the external port. In uncached mode the predictor still trains and exposes counters but cannot accelerate fetch. |
| QUEUE | Reserve two ordered result slots for simple ALU operations and tagged MUL. Other instructions drain the queue before execution, including exceptions. FpUnit requires direct retirement. |
| RF | Queued operand reads use 0 for combinational, 1 for synchronous read-old with same-edge correction. |
| LATENCY | Queued MUL uses the shared 32-bit multiplier set to 1, 3 or 6 advancing edges. RV64 adds upper cross terms. |
| BYPASS | In queued mode forward from the youngest matching entry only when its result arrives. Disabled consumers wait for writeback. |
| A | Decode LR/SC and AMOs. Requires external atomic memory service. |
| F, D | External FpUnit must validate expanded encodings and FS before asserting fp_ok. D requires F and a 64-bit bus. |
| SYSTEM | External privilege unit via sys, sys_ok and sys_data. ECALL reports cause 11 for mode adjustment by the privilege unit. |

The integer sweep ties external services low. Tests of atomicity, floating
point, privilege or Linux require their respective integrations. Configuration
errors use Syl compile_error. On the baseline compiler a parameterized error
can be deferred to an elaborated SystemVerilog time-zero diagnostic. The
negative tests check that diagnostic as well.

All signals are sampled before the rising edge. Reset is synchronous active
high, with boot sampled on the first live edge. Instruction addresses are
aligned to four bytes. Data addresses are exact, ds is log2(bytes), and
wd/rdata are right justified. A transfer completes on valid and ready.
Hold the response, including fault classification, at that edge. A failed
store must have no external effect. Instruction and data page faults take
precedence over access faults. A split fetch reports the faulting portion
in tval while retaining pc at the first halfword.

Drive redirect/target at a boundary for interrupts, during exception for
synchronous traps, or with an accepted SYSTEM return. The boundary precedes
a new instruction with no outstanding request. Keep redirect low while
waiting for either bus. Invalidate on address space changes. Retirement
has two lanes, pc/insn are the original instruction, expanded supplies the
32-bit execution encoding and rd=0 means no integer write. Trap outputs
remain asserted until redirected or reset.

## Ordered execution

The default direct path commits at execution. To select the scheduler,
append `--param QUEUE=true --param RF=1 --param LATENCY=6` to the emit
command. Prefix determines the admissible issue group. Both lanes
reserve destinations before issue. Independent younger ALU work can
execute while a product is pending. The two ordered slots permit up to
two retirements on a dual profile and one on a single profile. A pair
that names the same nonzero destination retires in separate cycles.
Only the oldest matching instruction is visible at the head. Operand
selection instead starts with the youngest matching prior instruction.
The V11 Producer and ReadOld cells enforce these two operand rules.

The full scheduler test crosses both widths, both RF choices, single
and dual issue, three multiplier latencies and bypass enabled or disabled.
Each of the 48 profiles repeats the IMC and ADD4 program under backpressure.
A second, always-ready stream checks WAW and RAW around delayed products
and compares enabled and disabled bypass timing. Native simulation separately
uses Syl's four-state interactive engine on a short cross-word program.
The externally connected privilege and Linux profiles use the direct
path. Their results do not cover the ordered queue.

An interrupt boundary has no simultaneous bus transfer, SYSTEM action,
retirement or exception. A retiring older instruction can overlap the fetch
of a younger one. If this masks the normal interrupt point, the scheduler
offers another one after the last result drains and before any subsequent
ordered effect. At most 15 uninterrupted issue groups are permitted before
forcing such a drain. Interrupts cannot split a pair already admitted.

For an exhaustive decoder check, run
`SYLC=sylc python3 -B cpu-lab/tests/riscv/test_compressed.py` with LLVM 22.1.8
(`llvm-mc`). For each width, it feeds all 49,152 low-two-bit non-11
halfwords into emitted RTL, then compares original and expanded disassembly.
LLVM's distinct spelling of hints and aliases is normalized. This check
includes F/D encodings at expansion time, before extension availability checks.

## Installing external fetch bindings

Provide `predictor.syl`, `source.syl`, `extension.syl`, or a combination in your own directory.
Run compiler commands outside directories containing a competing `cores/`
tree, since local imports can shadow the installed package.
The installer copies the host and selected bindings into a new package
root. Omitted roles use the defaults in `cores/riscv/bindings`. No core
source is edited. Each replacement must implement the cell signature
shown in the corresponding default file.

To share a decision, put a regular file named `policy.syl` beside at least
one replacement. For example, define `const RETAIN: bool = true` there
and add `use cores.riscv.bindings.policy.RETAIN` to both replacement files.
Use `if RETAIN` in each cell to select whether to keep history. This is an
ordinary Syl module, so it can also export a shared map. The installer
copies it verbatim, with no implicit policy from the host. Other unknown
`.syl` filenames are rejected. Reinstall into a fresh output after changes.
To remove the policy, remove its imports and file or omit those roles on
the next install. The integer lane check below does not validate front-end
imports. Emit V1 to check them. Run `python3 -B cpu-lab/tests/riscv/test_policy.py`
with the above tools and Yosys to exercise both installation paths.

```sh
work=$(mktemp -d)
mkdir "$work/custom"
cp cpu-lab/tests/riscv/bindings/test_predictor.syl "$work/custom/predictor.syl"
cp cpu-lab/tests/riscv/bindings/test_source.syl "$work/custom/source.syl"
python3 -B cpu-lab/cores/riscv/install.py --bindings "$work/custom" --out "$work/pkg"
sylc emit --package-root "$work/pkg" "$work/pkg/cores/riscv/v1.syl" \
  --top V1 --param X=64 --out "$work/custom.sv"
LAB="$work/pkg" SYLC=sylc python3 -B cpu-lab/tests/riscv/test_v1.py --architecture-only
SYLC=sylc python3 -B cpu-lab/tests/riscv/test_install.py
```

`Predictor<X,PREDICT>` looks up p before the advance edge. Produce
predict and destination using state, p and sequential only. With
PREDICT=false, deassert predict. Train on advance and control using
taken and resolved, with invalidate clearing history. The host counts
every advance with predict as a prediction, and every difference between
the chosen address and resolved as a miss. It gates the early lookup by
the actual aligned address, so an alias cannot inject a wrong-path word.

`InstructionSource<X,CACHE>` is the replaceable word provider. Return
found/data for lookup and neighbor_ok/neighbor for following, both aligned
byte addresses. Use the current state and these addresses only. A missing
neighbor is legal. An accepted, nonfaulting external reply drives fill
with word for lookup. Update state at the rising edge, prioritizing
invalidation over fill. Both valid outputs must be low with CACHE=false.
The host owns external bus handshakes, faults, redirects and split-word
assembly. Do not depend combinationally on fill, word or invalidate when
determining availability, as those inputs can depend on the bus request.

The installation test checks both widths with the default pair, a global
last-target predictor, a one-word source, and both replacements together.
It verifies unchanged host bytes, the full architectural differential, and
changed prediction and external fetch counts. The architecture-only option
retains ISA, trap and bus assertions while omitting expectations specific
to the default predictor, cache and pairing policy.

### Resize either table or both together

Use the repository root or the parent of the `cpu-lab` tree in a
`--products` SDK. Set `SYLC` to the absolute path to `sylc` or the installed
`bin/sylc-c`. This creates an editable copy outside the SDK.

```sh
work=$(mktemp -d)
mkdir "$work/custom"
for role in predictor source policy; do
    install -m 0644 "cpu-lab/tests/riscv/example/test_$role.syl" "$work/custom/$role.syl"
done
python3 -B cpu-lab/cores/riscv/install.py --bindings "$work/custom" --out "$work/pkg"
(cd "$work" && "$SYLC" emit --package-root pkg pkg/cores/riscv/v1.syl --top V1 --param X=64 --out v1.sv)
```

Edit `$work/custom/policy.syl`. The two imports
`use cores.riscv.bindings.policy.PREDICTOR_BITS` and
`use cores.riscv.bindings.policy.SOURCE_BITS` read values derived from
one `SHARED_BITS` declaration. Change 4 to 5 to grow both tables from
16 to 32 entries. To keep only the source at 16, set
`const SOURCE_BITS: nat = 4` in that same file. Reinstall and emit using
a new output directory for the package. Omitting either role restores
the corresponding built-in table, independent of the policy.

Each direct-mapped table has 2^bits entries. Index bits must be positive
and fit above the halfword (predictor) or word (source) offset. Storage
grows exponentially. The example tests 1 through 5 bits. Both source
ports use the same bounds. Run
`python3 -B cpu-lab/tests/riscv/test_geometry.py` with SYLC, Icarus and
vvp to check aliasing, invalidation and invalid settings on both widths.

## Installing a two-source integer operation

An optional third binding, `extension.syl`, replaces
`cores/riscv/bindings/extension.syl`. This example implements custom-1
XOR on lane 1 only, matching the installation example below.

```syl
cell Extension<X: nat, ENABLE: bool, LANE: nat>(
    ins: in UInt<32>, a: in UInt<X>, b: in UInt<X>,
    legal: out Bit, value: out UInt<X>,
) {
    if LANE == 1 {
        legal := (ins and 0xfe00707f) eq 0x2b
    } else {
        legal := 0
    }
    value := a xor b
}
```

Each lane has one combinational instance. Decode legal from ins and
compile-time parameters alone. The host supplies integer rs1/rs2 and
reserves rd on a successful decode. Side effects, state and delayed
responses are outside this adapter. ENABLE receives V1.ADD4 and gates
the default ADD4 implementation. LANE is zero for the first lane and
one for the second. Custom-0 (0x0b) is reserved for shared extensions.
Choose custom-1 (0x2b), custom-2 (0x5b) or custom-3 (0x7b) and match
the entire operation encoding. The host ignores claims outside custom
opcode space. A replacement owns the whole custom integer slot, so
preserve the default decode in it when ADD4 is also required.

With DUAL=true, a head operation supported only on lane 1 consumes
that lane alone, and an independent younger operation supported there
can pair with lane 0. With DUAL=false, unsupported lane 0 operations
trap. The same reservation, age and RAW/WAW rules apply to built-in
and external integer operations.

```sh
work=$(mktemp -d)
mkdir "$work/custom"
cp cpu-lab/tests/riscv/bindings/test_extension.syl "$work/custom/extension.syl"
python3 -B cpu-lab/cores/riscv/install.py --bindings "$work/custom" --out "$work/pkg"
sylc emit --package-root "$work/pkg" "$work/pkg/cores/riscv/v1.syl" \
  --top V1 --param X=64 --param DUAL=true --out "$work/custom.sv"
SYLC=sylc python3 -B cpu-lab/tests/riscv/test_extension.py
```

The test installs a custom XOR on each lane separately, compares the
retirement stream against a program using standard XOR, observes the
pair PCs, and verifies that removing the binding restores illegal traps.

### Integer binding compatibility

LANE selects an implementation site. For an instruction claimed by
both active lanes, the two results must agree for the same input operands.
Different encodings can implement different operations. A single-lane
installation is legal. Instruction semantics cannot depend on cache warmth,
pairing or the position of an instruction in its issue group.

Installing without parameters copies source only and reports V1_UNCHECKED.
For checked installation, pass the three parameters that reach the integer
adapter. For example, from the repository root with the custom directory
above and a fresh output path:

```sh
python3 -B cpu-lab/cores/riscv/install.py --bindings "$work/custom" --out "$work/checked" \
  --param X=64 --param ADD4=false --param DUAL=true
python3 -B cpu-lab/cores/riscv/install.py --check-installed "$work/checked" \
  --param X=64 --param ADD4=false --param DUAL=true
python3 -B cpu-lab/tests/riscv/test_lane_check.py
```

The first command checks staged source before publishing the package.
The second reads the current package, including any later changes.
Use SYLC and YOSYS to select the executables. Both full matrix scripts
run the same check on their actual LAB root and profile before simulation,
including when policy-specific counters are disabled. Save the output
directory for the per-case lane_check.json report. Recheck after changing
sources, compiler or settings. Direct compilation alone skips this check.

The SAT check uses arbitrary defined instruction and operand bits, including
operand combinations that may be unreachable in a particular register file.
It compares legal with different operands for each active lane. For DUAL=true
it also compares values where both legal outputs are high and the host
accepts the opcode as custom. A counterexample reports the binding path,
configuration and inputs. For clash inspect x0 and x1 on the same a and b.
For unstable compare legal on a,b and u,v. Missing tools, unsupported
logic and timeouts fail verification. Only combinational adapters are
supported. Agreement cannot detect a shared incorrect arithmetic function,
prove a specific operation is installed, or validate the ISA specification.
Separate instruction-level differential tests remain necessary.
