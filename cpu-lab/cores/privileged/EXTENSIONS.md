# V2 downstream privilege and translation policies

The installation unit is one ordinary Syl cell named Policy in
`extensions/policy.syl`. It can instantiate local cells and import other
packages. The fixed wrapper combines it with PolicySystem, the same RV64
implementation used by SystemCore. Existing SystemCore builds keep their
original ports and parameters and have no dependency on a policy file.

## Run the policy you are editing

Start at the editable project root created with `init C` from a
`--products` SDK. Set `SDK` to the absolute installation directory.
You need Python 3, Clang with RISC-V support, LLD, Icarus and vvp on PATH.
The SDK already copies [the full example](../../tests/privileged/example/test_policy.syl)
to `extensions/policy.syl`. Edit this file directly. If it is missing,
create it with the example’s port list or copy the example into that
location. Keep the shared cores and packages read-only.

```sh
export SYLC="$SDK/bin/sylc-c"
work=$(mktemp -d)
python3 -IB tests/privileged/test_install.py --lab . --out "$work/first" \
    --firmware tests/privileged/test_doorbell.S
```

Replace the firmware path with your own `.S` file and choose a fresh
output directory on each run. All relative paths start at your shell's
working directory. `--lab` selects the project even when CPU_LAB points
elsewhere. Add `--cache` for physical I/D caching. With `--disabled`,
the runner builds SystemCore without either policy and can run after you
remove your policy file. The runner defines POLICY in the assembly and
testbench only for enabled runs.

The runner links RV64IMA_Zicsr code at 0x80000000, pads the flat image
to 65536 bytes and simulates with waits and retries. End within 5000
cycles by writing word 0x5555 to physical address 0x100000. The full
trace goes to `test.log` in the output directory and to stdout on
success. A successful run confirms completion. Check your own expected
values against the policy and event rows described below.

For example, the shipped policy blocks an S load from virtual page 6.
In a scratch project, change the page number in `page_fault` from 6 to
8 and rerun with `--out "$work/second"`. The event with reason 13 and
badaddr 0x6000 disappears. The physical veto still raises reason 5 at
virtual address 0x7000. To check which source was compiled, compare
the policy digest in `install.json` with your file.

With **no arguments**, `python3 -IB tests/privileged/test_install.py`
runs the shipped example in a separate scratch project with both cache
settings and checks the illegal instruction fallback after removal.
This check never reads your policy. Run `python3 -IB tests/privileged/test_policy_run.py`
to exercise the runner with a modified scratch policy and failure cases.

## Build RTL separately

For RTL alone, use the same installer as the runner. A project without
the product tests can use this path with its own `extensions/policy.syl`.
If your SDK omits the tests and you need a starter file, initialize
a fresh project from a `--products` SDK and copy its `extensions/policy.syl`.
For a source checkout set SYLC to the absolute compiler path.

```sh
work=$(mktemp -d)
python3 -IB cores/privileged/install_policy.py --lab . --out "$work/user"
python3 -IB cores/privileged/install_policy.py --lab . --out "$work/base" --disabled
```

The installer also accepts `--cache` and `--fp` (F/D). Each build saves
core.sv, sources.json with source URIs and spans, and install.json with
top, parameters and SHA-256 digests. Enabled builds copy the wrapper
from installed.syl.in. Invalid ports or combinational feedback stop
compilation. For other peripherals supply a bench with the physical
port described in [README.md](README.md).

## CSR service

For a CSR-only starting point see [test_effect.syl](../../tests/privileged/example/test_effect.syl)
and its [firmware](../../tests/privileged/example/test_effect.S).
Signals are synchronous, sampled before
each rising edge. State belongs to the downstream cell. Reset all local
state through rst. Mode codes are U=0, S=1, M=3.

* request means the oldest instruction is a custom CSR operation. The host
  owns the custom windows 0x800–0x8ff (U), 0x5c0–0x5ff (S) and
  0x7c0–0x7ff (M). Outside these windows the policy cannot override
  architectural behavior. InstalledCore leaves the built-in doorbell off.
* Decode csr in exactly one place. Return allow only for implemented
  operations and permitted access. The host also enforces the minimum
  privilege encoded by the address. Rejection traps with cause 2 and
  suppresses writes. mode, status, satp, pc and insn provide context.
* reading and writing are architectural intent flags, including CSRRW
  rd=x0 and CSRRS/CSRRC zero-source suppression. source is the GPR value
  or zero-extended immediate. Return the old CSR contents on data. The
  host computes value for write, set and clear. Never feed value or
  commit back into data or allow.
* Use commit and writing for state updates. For read side effects use
  commit and reading. request alone confers no authority. The host gates
  effect and flush with commit. Assert effect to publish an event and
  flush to invalidate all TLB entries before the next fetch. These are
  one-edge notifications. A device requiring backpressure needs a separate
  buffering protocol. Keep state updates local until commit.

## Memory service

When both vetoes target the same access class, define that class once
inside Policy. To try this in the sample, replace its last two assignments
with the three lines inside the following cell. Keep physical addresses
out of the virtual decision.

```syl
cell LoadVeto(
    effective: in UInt<2>, op: in UInt<3>, ptw: in Bit,
    va: in UInt<64>, pa: in UInt<64>,
    page_fault: out Bit, deny: out Bit,
) {
    signal s_load: Bit := (effective eq 1) and (op eq 1)
    page_fault := s_load and ((va >> 12) eq 6)
    deny := s_load and not ptw and (pa eq 0x80007000)
}
```

* valid is a level throughout a memory operation. op codes are fetch 0,
  load 1, store 2, AMO read 5 and SC check 6. AMOs can have more than one
  MMU operation. va is the virtual byte address. effective includes MPRV.
  page_fault rejects before translation. Derive it only from request-side
  information and registered policy state, stable until completion.
* deny adds a physical access fault to PMP. It may use pa and ptw. Page
  table reads use supervisor access regardless of the originating mode.
  Address checks apply at probe, and pa may still hold a previous address
  before translation. Neither policy signal can override an existing fault
  or grant access forbidden by the base MMU. tlb_hit is an observation
  during lookup. done marks completion and failed marks failure. These
  observations must not drive combinational admission. If counting complete
  MMU operations, qualify with valid and done. For one event per CSR use
  commit, independently of memory stalls.
* InstalledCore exports all SystemCore ports plus accepted (custom CSR
  committed), event_valid, event_data (computed CSR value), flushed
  (invalidation scheduled) and policy_fault (a failed operation with an
  asserted policy veto). A base fault can coincide with the veto.
  Inspect the ordinary trap, reason, badaddr and
  target for architectural results. The testbench prints policy rows as
  PC, instruction, accepted, event_valid, qualified data, flushed and
  policy_fault. Each event row carries PC, mode, status, instruction, rd,
  qualified result, trap, IRQ, reason, bad address and destination.

The sample combines a one-use S grant, a read-only ticket on passive reads,
an invalidation command, a virtual page restriction and a physical address
restriction. Its physical restriction is an exact start-address comparison,
not a general byte-range protection mechanism. Use PMP for range protection.
