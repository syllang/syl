# RISC-V floating-point execution

`FpUnit<X, D>` executes one expanded instruction combinationally. X is the integer
register width. An independent memory provides three concurrent reads and one
commit-only write for f0 through f31. Both profiles keep 64 physical bits per
entry and box single-precision writes. Uninitialized rows read as raw zero.
A narrow arithmetic operand whose upper bits are not all ones is treated as
a canonical quiet NaN. Stores and bit moves read the original payload.

The F profile implements FLW/FSW, FADD, FSUB, FMUL, FDIV, FSQRT, FMADD,
FMSUB, FNMSUB, FNMADD, FSGNJ/N/X, FMIN/MAX, FLE/LT/EQ, FCLASS, FMV and
FCVT to/from W and WU. RV64 adds L and LU conversions. D adds the
double-precision family, FLD/FSD and S/D conversions. FMV.X.D and FMV.D.X
require RV64. The core adapter rejects D on a 32-bit memory port. Compressed
loads and stores arrive through V1's expander.

Finite operands normalize to a common bias of 4096. The multiply-accumulate
path retains all 106 product bits for cancellation, aligns in 128 bits,
and rounds once. Division and square root share an unrolled 56-step restoring
recurrence. Final rounding supports RNE, RTZ, RDN, RUP, RMM and dynamic frm.
Reserved rounding modes are illegal. Tininess is detected after rounding.
The five exception outputs use NV, DZ, OF, UF, NX from high to low. The
design targets functional simulation and synthesis checks. The long
combinational path has no measured clock-frequency guarantee.

## Integration

Use `cores.fp.port.FpPort` with V1's expanded instruction and integer source,
the right-justified memory response, and Priv's status and frm. `fp_ok`
includes the FS enable. The core resolves alignment, memory faults and stalls
before raising retire. On that edge FpPort commits the FP write, publishes
the flags and marks FS dirty on an FP write or raised flag. Priv owns sticky
fflags, frm and fcsr. Integer destinations go to the V1 register file.
The FP store data and integer result channels are meaningful only for their
respective instruction types.

`cores.fp.v1.FpV1` combines V1, Priv and the FP port in a bare machine-mode
profile with separate instruction and data ports. It omits virtual memory,
PMP enforcement, atomics and interrupts. The cached RV64IMAFD test uses
`cores.privileged.system.SystemCore` instead, on its physical memory port.

## Reproduce from cpu-lab

Use Python 3, sylc on PATH (or export SYLC), Yosys, Verilator, make,
GCC/G++, Icarus, and Clang with the RISC-V targets, LLD and llvm-objcopy.

```sh
python3 -B tests/fp/test_structure.py
python3 -B tests/fp/test_unit.py --iterations 10000 --seed 20261230
python3 -B tests/fp/test_core.py
python3 -B tests/fp/test_atomic.py
```

The first two commands use only the FP hardware. The structural check exercises
native simulation and checks the 32 × 64 3R1W memory in Yosys. Differential
tests drive the Verilated hardware with randomized and directed operands.
The runner fetches the pinned Berkeley SoftFloat Release 3e ZIP for a temporary
reference build, or accepts `--archive /path/to/SoftFloat-3e.zip` offline.
Its SHA-256 is checked before extraction. The BSD-licensed library is confined
to the test executable. The ARM default-NaN specialization gives canonical
NaNs with tininess after rounding selected explicitly. The reference driver
applies RISC-V NaN-to-integer clipping and checks bit operations separately.

The remaining tests also require the V1, Priv, prefix and extension packages.
The last test additionally uses the MMU. The core test assembles and runs
RV64IMFDC dual, RV32IMFC single, and RV64IMFC dual programs, including fault
recovery and FCSR checks. Native simulation must reject RV32+D at FpPort.
The cached SystemCore program checks overlapping floating-point and atomic
accesses, reservation loss and writeback. These runs do not imply validation
of every bus, privilege mode or issue configuration.
